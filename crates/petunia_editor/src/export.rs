//! Export: sprite sheet (PNG + JSON), GIF per clip, runtime JSON for the Godot runtime.
//!
//! [`Editor::prepare_export`] snapshots what the export needs (document and decoded images) into
//! an [`ExportJob`], so the CPU-heavy work in [`ExportJob::run`] can run without holding the
//! session lock. Disk output happens here, in the editor layer; `petunia_bake` only returns bytes.

use std::fs;
use std::path::{Path, PathBuf};

use petunia_bake::{
    GifOptions, Image, Layout, MemoryImages, RenderOptions, RuntimeExportOptions, Scene,
    SheetOptions, encode_gif, export_runtime, pack_sheet, render_clips,
};
use petunia_core::doc::Document;
use petunia_core::id::{ClipId, Id, SkeletonId, parse_hex_id};
use petunia_format::{ExportSettings, slugify};
use serde::{Deserialize, Serialize};

use crate::editor::Editor;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportKind {
    /// `dest` is the PNG file; the JSON atlas is written next to it.
    Sheet,
    /// `dest` is a folder; one `<project>-<clip>.gif` per clip.
    Gif,
    /// `dest` is a folder; `<name>.json` and the atlas page(s).
    Runtime,
}

impl ExportKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "sheet" => Some(Self::Sheet),
            "gif" => Some(Self::Gif),
            "runtime" => Some(Self::Runtime),
            _ => None,
        }
    }
}

/// Everything an export needs, detached from the session.
pub struct ExportJob {
    doc: Document,
    skeleton: SkeletonId,
    images: MemoryImages,
    settings: ExportSettings,
    kind: ExportKind,
    dest: PathBuf,
}

/// What an export wrote.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ExportReport {
    pub files: Vec<PathBuf>,
    pub message: String,
}

fn parse_clip(s: &str) -> Result<ClipId, String> {
    parse_hex_id(s)
        .map(ClipId::from_raw)
        .map_err(|e| format!("bad clip id {s:?}: {e}"))
}

/// Check the numbers a dialog sent; the wire is not trusted.
pub fn validate_settings(s: &ExportSettings) -> Result<(), String> {
    if !(1..=32).contains(&s.scale) || !(1..=32).contains(&s.gif_scale) {
        return Err("scale must be between 1 and 32".into());
    }
    if s.padding > 64 {
        return Err("padding must be at most 64".into());
    }
    if s.columns > 1024 {
        return Err("columns must be at most 1024".into());
    }
    if s.layout != "packed" && s.layout != "grid" {
        return Err(format!("unknown layout {:?}", s.layout));
    }
    if s.runtime_name.contains(['/', '\\']) {
        return Err("the runtime file name must not contain slashes".into());
    }
    Ok(())
}

impl Editor {
    /// Remember `settings` for the project and snapshot an export. Errors are user-facing text.
    pub fn prepare_export(
        &mut self,
        kind: ExportKind,
        mut settings: ExportSettings,
        dest: &Path,
    ) -> Result<ExportJob, String> {
        validate_settings(&settings)?;
        if !self.doc.skeletons.contains_key(&self.skeleton) {
            return Err("there is no skeleton to export".into());
        }
        let parent = if kind == ExportKind::Sheet {
            dest.parent().unwrap_or(dest)
        } else {
            dest
        };
        settings.last_dir = parent.display().to_string();
        self.io.export = settings.clone();
        self.persist_view_state();
        let mut images = MemoryImages::default();
        for id in self.doc.assets.keys() {
            let Some(png) = self.images.png(&self.doc, self.path.as_deref(), *id) else {
                continue;
            };
            if let Ok(img) = Image::from_png(&png) {
                images.insert(*id, img);
            }
        }
        Ok(ExportJob {
            doc: self.doc.clone(),
            skeleton: self.skeleton,
            images,
            settings,
            kind,
            dest: dest.to_path_buf(),
        })
    }

    /// Put the outcome of [`ExportJob::run`] in the status bar.
    pub fn finish_export(&mut self, result: &Result<ExportReport, String>) {
        self.message = match result {
            Ok(r) => r.message.clone(),
            Err(e) => format!("Export failed: {e}"),
        };
    }
}

impl ExportJob {
    pub fn run(self) -> Result<ExportReport, String> {
        match self.kind {
            ExportKind::Sheet => self.run_sheet(),
            ExportKind::Gif => self.run_gif(),
            ExportKind::Runtime => self.run_runtime(),
        }
    }

    fn clip_ids(&self, chosen: &[String]) -> Result<Option<Vec<ClipId>>, String> {
        if chosen.is_empty() {
            return Ok(None);
        }
        chosen
            .iter()
            .map(|s| parse_clip(s))
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    fn scene(&self) -> Result<Scene, String> {
        Scene::new(&self.doc, self.skeleton, &self.images).map_err(|e| e.to_string())
    }

    fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    fn run_sheet(self) -> Result<ExportReport, String> {
        let s = &self.settings;
        let scene = self.scene()?;
        let ids = self.clip_ids(&s.clips)?;
        let compiled = scene
            .compile_clips(&self.doc, ids.as_deref())
            .map_err(|e| e.to_string())?;
        if compiled.is_empty() {
            return Err("the project has no clips to export".into());
        }
        let refs: Vec<_> = compiled.iter().map(|(_, c)| c).collect();
        let rendered = render_clips(
            &scene,
            &refs,
            &RenderOptions {
                scale: s.scale,
                shared_bounds: false,
                ..RenderOptions::default()
            },
        )
        .map_err(|e| e.to_string())?;
        let png_path = if self
            .dest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        {
            self.dest.clone()
        } else {
            self.dest.with_extension("png")
        };
        let image_name = png_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sheet.png".into());
        let layout = if s.layout == "grid" {
            Layout::Grid {
                columns: (s.columns > 0).then_some(s.columns),
                rows: None,
            }
        } else {
            Layout::Packed
        };
        let sheet = pack_sheet(
            &rendered,
            &SheetOptions {
                layout,
                padding: s.padding,
                trim: s.trim && s.layout != "grid",
                image_name,
                ..SheetOptions::default()
            },
        )
        .map_err(|e| e.to_string())?;
        let png = sheet.image.to_png().map_err(|e| e.to_string())?;
        let json_path = png_path.with_extension("json");
        Self::write(&png_path, &png)?;
        Self::write(&json_path, sheet.atlas.to_json_hash().as_bytes())?;
        let (w, h) = sheet.atlas.size;
        Ok(ExportReport {
            message: format!(
                "Exported sprite sheet {} ({w}x{h}, {} frame(s), {} clip(s)) and {}",
                png_path.display(),
                sheet.atlas.frames.len(),
                rendered.len(),
                json_path.display()
            ),
            files: vec![png_path, json_path],
        })
    }

    fn run_gif(self) -> Result<ExportReport, String> {
        let s = &self.settings;
        let scene = self.scene()?;
        let ids = self.clip_ids(&if s.gif_clip.is_empty() {
            Vec::new()
        } else {
            vec![s.gif_clip.clone()]
        })?;
        let compiled = scene
            .compile_clips(&self.doc, ids.as_deref())
            .map_err(|e| e.to_string())?;
        if compiled.is_empty() {
            return Err("the project has no clips to export".into());
        }
        let opts = RenderOptions {
            scale: s.gif_scale,
            ..RenderOptions::default()
        };
        let project = slugify(&self.doc.settings.name);
        let mut files = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for (id, clip) in &compiled {
            let rendered = render_clips(&scene, &[clip], &opts)
                .map_err(|e| e.to_string())?
                .remove(0);
            let gif = encode_gif(&rendered, &GifOptions::default()).map_err(|e| e.to_string())?;
            let name = self
                .doc
                .clips
                .get(id)
                .map(|c| c.name.as_str())
                .unwrap_or("clip");
            let mut stem = format!("{project}-{}", slugify(name));
            if used.contains(&stem) {
                stem = format!("{stem}-{}", id.short_hex());
            }
            used.push(stem.clone());
            let path = self.dest.join(format!("{stem}.gif"));
            Self::write(&path, &gif)?;
            files.push(path);
        }
        Ok(ExportReport {
            message: format!("Exported {} GIF(s) to {}", files.len(), self.dest.display()),
            files,
        })
    }

    fn run_runtime(self) -> Result<ExportReport, String> {
        let s = &self.settings;
        let ids = self.clip_ids(&s.clips)?;
        let name = if s.runtime_name.trim().is_empty() {
            slugify(&self.doc.settings.name)
        } else {
            s.runtime_name.trim().to_string()
        };
        let out = export_runtime(
            &self.doc,
            self.skeleton,
            ids.as_deref(),
            &self.images,
            &RuntimeExportOptions {
                name,
                include_bone_ids: s.runtime_bone_ids,
                ..RuntimeExportOptions::default()
            },
        )
        .map_err(|e| e.to_string())?;
        let files = out.files();
        out.write_to_dir(&self.dest).map_err(|e| e.to_string())?;
        let paths: Vec<PathBuf> = files
            .iter()
            .map(|f| {
                let mut p = self.dest.clone();
                p.extend(f.path.split('/'));
                p
            })
            .collect();
        Ok(ExportReport {
            message: format!(
                "Exported runtime JSON ({} file(s)) to {}",
                paths.len(),
                self.dest.display()
            ),
            files: paths,
        })
    }
}
