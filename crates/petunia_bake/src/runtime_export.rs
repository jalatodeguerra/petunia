//! Runtime export: `runtime_format::v2` as JSON and/or the compact binary encoding (`<name>.bin`,
//! see `petunia_core::runtime_format::bin`) plus the atlas PNG page(s) it points at.
//!
//! # How images are referenced
//!
//! The file carries what a runtime needs:
//!
//! - Every `Sprite` attachment and every `Sequence` cel names an **atlas region index**
//!   (`region`). Linked cels and equal sprites share one index.
//! - `atlas.regions[i]` gives `page` (index into `atlas.pages`), `rect` = `[x, y, w, h]` in
//!   page pixels (origin top-left, Y down), `rotated` (always `false` here), `trim_offset` =
//!   `[x, y]` of the stored rect inside the original image, and `original_size` = `[w, h]` of
//!   the original image.
//! - `atlas.pages[p].image_path` is the PNG file name, relative to the JSON file's folder.
//! - Sprite `pivot` and cel `offset` are relative to the top-left of the **original, untrimmed**
//!   image (the asset's `region` sub-rectangle for sprites). A runtime draws the stored rect
//!   `trim_offset` pixels in from that corner. Fully transparent images are stored as a
//!   1x1 transparent pixel.
//! - A `mesh` names a region too. Its `uvs` are normalized to the **original, untrimmed** image,
//!   so a runtime maps a texel to the page as `uv * original_size - trim_offset`. Regions that a
//!   mesh uses are therefore never trimmed (`trim_offset` is `[0, 0]`), and a mesh may sample the
//!   extruded border of its rect without picking up opaque pixels from a trimmed edge.
//! - Raster (drawn) cels are flattened to one image per cel; their tile bounding-box corner is
//!   folded into the cel `offset`, so runtimes need no extra rule.
//!
//! # Formats
//!
//! [`RuntimeExportOptions::format`] picks `<name>.json`, `<name>.bin` or both. The two hold the same
//! data and load to identical rigs; the binary is several times smaller and loads without a JSON
//! parser. Atlas pages are the same either way.
//!
//! Regions with identical pixels share one rectangle on the page. Pixels near the edges are
//! extruded by `extrude` pixels and separated by `padding` to avoid bleeding when filtered.

use std::path::Path;

use glam::Vec2;
use petunia_core::doc::Document;
use petunia_core::id::{ClipId, SkeletonId};
use petunia_core::runtime::CompiledAttachmentKind;
use petunia_core::runtime_format::bin;
use petunia_core::runtime_format::v2::{self, Atlas, AtlasPage, AtlasRegion, RuntimeFile};

use crate::error::BakeError;
use crate::image::Image;
use crate::packer::pack_pages;
use crate::scene::Scene;
use crate::sheet::{blit_extruded, dedupe_images};
use crate::source::ImageSource;

/// Which encodings of the runtime file to write.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RuntimeFormat {
    #[default]
    Json,
    /// `<name>.bin` only.
    Binary,
    /// `<name>.json` and `<name>.bin`.
    Both,
}

impl RuntimeFormat {
    pub fn has_json(self) -> bool {
        matches!(self, RuntimeFormat::Json | RuntimeFormat::Both)
    }
    pub fn has_binary(self) -> bool {
        matches!(self, RuntimeFormat::Binary | RuntimeFormat::Both)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RuntimeExportOptions {
    /// File stem: writes `<name>.json` and `<name>.atlas.png` (`<name>.atlas<N>.png` for several pages).
    pub name: String,
    /// Largest page side in pixels.
    pub max_page_size: u32,
    pub padding: u32,
    pub extrude: u32,
    /// Store only the non-transparent part of each image.
    pub trim: bool,
    pub dedupe: bool,
    pub power_of_two: bool,
    /// Write the hot-reload ID table (`ids`: bones, slots, attachments, constraints, skins, masks,
    /// events and clips; plus the older `bone_ids`).
    pub include_bone_ids: bool,
    /// Which encodings to write.
    pub format: RuntimeFormat,
}

impl Default for RuntimeExportOptions {
    fn default() -> Self {
        Self {
            name: "skeleton".into(),
            max_page_size: 2048,
            padding: 1,
            extrude: 1,
            trim: true,
            dedupe: true,
            power_of_two: false,
            include_bone_ids: false,
            format: RuntimeFormat::Json,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ExportFile {
    /// Relative path, `/` separated.
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RuntimeExport {
    pub format: RuntimeFormat,
    pub json_path: String,
    /// Always filled; only written by [`RuntimeExport::files`] when the format asks for JSON.
    pub json: String,
    pub binary_path: String,
    /// The binary encoding of the same file; always filled.
    pub binary: Vec<u8>,
    /// Atlas page PNGs.
    pub pages: Vec<ExportFile>,
    /// The structured form of `json`.
    pub file: RuntimeFile,
}

impl RuntimeExport {
    /// Every file of the export (as chosen by `format`): JSON, then binary, then the pages.
    pub fn files(&self) -> Vec<ExportFile> {
        let mut v = Vec::new();
        if self.format.has_json() {
            v.push(ExportFile {
                path: self.json_path.clone(),
                bytes: self.json.clone().into_bytes(),
            });
        }
        if self.format.has_binary() {
            v.push(ExportFile {
                path: self.binary_path.clone(),
                bytes: self.binary.clone(),
            });
        }
        v.extend(self.pages.iter().cloned());
        v
    }

    /// Write every file into `dir`. Each file is written to a temporary name and renamed into
    /// place, and the JSON goes last, so a reader that finds the new JSON also finds its pages
    /// and never sees a half-written file.
    pub fn write_to_dir(&self, dir: &Path) -> Result<(), BakeError> {
        std::fs::create_dir_all(dir)?;
        let files = self.files();
        // `files()` lists the JSON first; write the pages, then the JSON.
        for f in files.iter().skip(1).chain(files.first()) {
            let mut p = dir.to_path_buf();
            p.extend(f.path.split('/'));
            let mut tmp = p.clone().into_os_string();
            tmp.push(".tmp");
            let tmp = std::path::PathBuf::from(tmp);
            if let Err(e) = std::fs::write(&tmp, &f.bytes).and_then(|()| std::fs::rename(&tmp, &p))
            {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
        }
        Ok(())
    }
}

/// Compile `skeleton` and the chosen clips (`None` = every clip of the skeleton), pack all the
/// pixels they can show into an atlas and produce the runtime JSON and page PNGs.
pub fn export_runtime(
    doc: &Document,
    skeleton: SkeletonId,
    clips: Option<&[ClipId]>,
    images: &dyn ImageSource,
    opts: &RuntimeExportOptions,
) -> Result<RuntimeExport, BakeError> {
    if opts.name.is_empty() || opts.name.contains(['/', '\\']) {
        return Err(BakeError::Invalid(
            "export name must be a plain file stem".into(),
        ));
    }
    let scene = Scene::new(doc, skeleton, images)?;
    let (clip_ids, compiled): (Vec<u64>, Vec<_>) = scene
        .compile_clips(doc, clips)?
        .into_iter()
        .map(|(id, c)| (id.0.get(), c.clip))
        .unzip();

    // Regions a mesh samples are never trimmed (see the module docs).
    let mesh_regions: std::collections::BTreeSet<usize> = scene
        .rig
        .attachments
        .iter()
        .chain(
            scene
                .rig
                .skins
                .iter()
                .flat_map(|s| s.attachments.iter().map(|e| &e.payload)),
        )
        .filter_map(|a| match &a.kind {
            CompiledAttachmentKind::Mesh(m) => Some(m.region as usize),
            _ => None,
        })
        .collect();

    // Region pixels, trimmed.
    let mut stored: Vec<Image> = Vec::with_capacity(scene.regions.len());
    let mut trim: Vec<[i32; 2]> = Vec::with_capacity(scene.regions.len());
    let mut original: Vec<[u32; 2]> = Vec::with_capacity(scene.regions.len());
    for (ri, r) in scene.regions.iter().enumerate() {
        original.push([r.image.width, r.image.height]);
        if opts.trim && !mesh_regions.contains(&ri) {
            trim.push([r.content.x, r.content.y]);
            stored.push(r.image.crop(r.content));
        } else {
            trim.push([0, 0]);
            stored.push(r.image.clone());
        }
    }

    // Pack uniques.
    let (unique_of, uniques) = dedupe_images(&stored, opts.dedupe);
    let e = opts.extrude;
    let pad = opts.padding;
    let sizes: Vec<(u32, u32)> = uniques
        .iter()
        .map(|&u| {
            (
                stored[u].width + 2 * e + pad,
                stored[u].height + 2 * e + pad,
            )
        })
        .collect();
    let (placements, dims) = if sizes.is_empty() {
        (Vec::new(), vec![(1, 1)])
    } else {
        pack_pages(&sizes, pad, 0, opts.power_of_two, opts.max_page_size)?
    };
    let mut pages: Vec<Image> = dims.iter().map(|&(w, h)| Image::new(w, h)).collect();
    for (k, &u) in uniques.iter().enumerate() {
        let p = placements[k];
        blit_extruded(&mut pages[p.page], &stored[u], p.x + e, p.y + e, e);
    }
    let page_name = |i: usize| {
        if pages.len() == 1 {
            format!("{}.atlas.png", opts.name)
        } else {
            format!("{}.atlas{}.png", opts.name, i)
        }
    };
    let atlas = Atlas {
        pages: (0..pages.len())
            .map(|i| AtlasPage {
                image_path: page_name(i),
            })
            .collect(),
        regions: (0..stored.len())
            .map(|i| {
                let p = placements[unique_of[i]];
                AtlasRegion {
                    page: p.page as u32,
                    rect: [p.x + e, p.y + e, stored[i].width, stored[i].height],
                    rotated: false,
                    trim_offset: trim[i],
                    original_size: original[i],
                }
            })
            .collect(),
    };

    // Fold raster tile origins into cel offsets.
    let mut rig = scene.rig.clone();
    let skin_payloads = rig
        .skins
        .iter_mut()
        .flat_map(|s| s.attachments.iter_mut().map(|e| &mut e.payload));
    for a in rig.attachments.iter_mut().chain(skin_payloads) {
        if let CompiledAttachmentKind::Sequence { cels } = &mut a.kind {
            for c in cels {
                // Empty cels (a skin lacking a cel) have no region.
                if let Some(r) = scene.regions.get(c.region as usize) {
                    c.offset += Vec2::new(r.origin.0 as f32, r.origin.1 as f32);
                }
            }
        }
    }

    let file =
        v2::to_runtime_file_with_clip_ids(&rig, &compiled, &clip_ids, atlas, opts.include_bone_ids);
    let json = v2::to_json(&file);
    let binary = bin::encode_file(&file);
    let mut out_pages = Vec::with_capacity(pages.len());
    for (i, img) in pages.iter().enumerate() {
        out_pages.push(ExportFile {
            path: page_name(i),
            bytes: img.to_png()?,
        });
    }
    Ok(RuntimeExport {
        format: opts.format,
        json_path: format!("{}.json", opts.name),
        json,
        binary_path: format!("{}.bin", opts.name),
        binary,
        pages: out_pages,
        file,
    })
}
