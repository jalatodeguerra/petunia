//! The `PetuniaRig` asset: a compiled rig, its clips and the atlas, loaded from runtime JSON.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::asset::io::Reader;
use bevy::asset::{Asset, AssetLoader, LoadContext};
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use petunia_core::runtime::{CompiledClip, CompiledRig};
use petunia_core::runtime_format::v2::IdTable;
use petunia_core::runtime_format::{self, Loaded, bin, v1};

/// One packed image. `rect` is in page pixels (origin top-left, Y down).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    pub page: usize,
    /// `[x, y, w, h]` of the stored (trimmed) pixels on the page.
    pub rect: [u32; 4],
    /// Offset of the stored rect inside the original, untrimmed image.
    pub trim: [i32; 2],
    pub original: [u32; 2],
}

/// Atlas lookup: region index to page pixels, trim and original size.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Atlas {
    /// Page image paths, relative to the JSON file.
    pub pages: Vec<String>,
    pub regions: Vec<Region>,
}

impl Atlas {
    /// Rotated regions are not produced by `petunia_bake` and are rejected rather than drawn wrong.
    pub fn from_v1(a: &v1::Atlas) -> Result<Atlas, PetuniaLoadError> {
        let mut regions = Vec::with_capacity(a.regions.len());
        for (i, r) in a.regions.iter().enumerate() {
            if r.rotated {
                return Err(PetuniaLoadError::Unsupported(format!(
                    "atlas region {i} is rotated"
                )));
            }
            if r.page as usize >= a.pages.len() {
                return Err(PetuniaLoadError::Unsupported(format!(
                    "atlas region {i} uses page {} but there are {} pages",
                    r.page,
                    a.pages.len()
                )));
            }
            regions.push(Region {
                page: r.page as usize,
                rect: r.rect,
                trim: r.trim_offset,
                original: r.original_size,
            });
        }
        Ok(Atlas {
            pages: a.pages.iter().map(|p| p.image_path.clone()).collect(),
            regions,
        })
    }

    pub fn region(&self, index: u32) -> Option<&Region> {
        self.regions.get(index as usize)
    }
}

/// Why a runtime file could not be loaded.
#[derive(Debug)]
pub enum PetuniaLoadError {
    Io(std::io::Error),
    Utf8(std::str::Utf8Error),
    Format(String),
    Unsupported(String),
}

impl fmt::Display for PetuniaLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PetuniaLoadError::Io(e) => write!(f, "could not read the rig: {e}"),
            PetuniaLoadError::Utf8(e) => write!(f, "the rig is not UTF-8 text: {e}"),
            PetuniaLoadError::Format(e) => write!(f, "invalid Petunia runtime file: {e}"),
            PetuniaLoadError::Unsupported(e) => write!(f, "unsupported Petunia runtime file: {e}"),
        }
    }
}

impl std::error::Error for PetuniaLoadError {}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// A loaded runtime export: compiled rig, clips, atlas and the atlas page images.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct PetuniaRig {
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    /// The same clips with `looping` inverted. Core wraps time by the clip's own flag, so
    /// `play(.., looping)` picks the variant that matches the request.
    clips_inverted: Vec<CompiledClip>,
    pub atlas: Atlas,
    /// One image per atlas page. Skin images live on the same pages (their regions come from
    /// the export), so skins need no pages of their own.
    pub pages: Vec<Handle<Image>>,
    /// The hot-reload ID table of the file (v2.2+; for older files only the bone ids, if any).
    /// Used to carry live state across a reload.
    pub ids: Option<IdTable>,
    /// Identifies these contents: unique per load or parse (a clone keeps it: call [`PetuniaRig::touch`] after editing one). A skeleton compares it
    /// to know that the asset's contents were swapped, whatever the sizes and names.
    generation: u64,
}

impl PetuniaRig {
    /// The content generation (see [`PetuniaRig::touch`]).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Mark the contents as changed after editing the public fields in place (for example through
    /// `Assets::get_mut`), so skeletons rebuild what they derived from it.
    pub fn touch(&mut self) {
        self.generation = next_generation();
    }

    /// Parse runtime JSON (format v1 or v2). The page handles are left empty: the asset loader
    /// fills them in, tests and tools that never draw can leave them out.
    pub fn from_json(text: &str) -> Result<PetuniaRig, PetuniaLoadError> {
        let loaded = runtime_format::load_file_json(text)
            .map_err(|e| PetuniaLoadError::Format(e.to_string()))?;
        PetuniaRig::from_loaded(loaded)
    }

    /// Parse the binary runtime format (magic `PTNB`, see `petunia_core::runtime_format::bin`).
    pub fn from_bin(bytes: &[u8]) -> Result<PetuniaRig, PetuniaLoadError> {
        let loaded = bin::load_bin(bytes).map_err(|e| PetuniaLoadError::Format(e.to_string()))?;
        PetuniaRig::from_loaded(loaded)
    }

    /// Like [`PetuniaRig::from_json`] for raw bytes: the binary format if the bytes start with
    /// its magic, JSON otherwise.
    pub fn from_bytes(bytes: &[u8]) -> Result<PetuniaRig, PetuniaLoadError> {
        if bin::is_binary(bytes) {
            return PetuniaRig::from_bin(bytes);
        }
        let text = std::str::from_utf8(bytes).map_err(PetuniaLoadError::Utf8)?;
        PetuniaRig::from_json(text)
    }

    fn from_loaded(loaded: Loaded) -> Result<PetuniaRig, PetuniaLoadError> {
        let Loaded {
            rig,
            clips,
            atlas,
            bone_ids,
            ids,
            ..
        } = loaded;
        let atlas = Atlas::from_v1(&atlas)?;
        // Skins are selected by name, so a name must mean one skin.
        let mut seen = std::collections::BTreeSet::from([rig.default_skin.as_str()]);
        if let Some(s) = rig.skins.iter().find(|s| !seen.insert(s.name.as_str())) {
            return Err(PetuniaLoadError::Unsupported(format!(
                "duplicate skin name {:?}",
                s.name
            )));
        }
        let ids = ids.or_else(|| {
            bone_ids.map(|bones| IdTable {
                bones,
                ..IdTable::default()
            })
        });
        let clips_inverted = clips
            .iter()
            .map(|c| {
                let mut c = c.clone();
                c.looping = !c.looping;
                c
            })
            .collect();
        Ok(PetuniaRig {
            rig,
            clips,
            clips_inverted,
            atlas,
            pages: Vec::new(),
            ids,
            generation: next_generation(),
        })
    }

    pub fn clip_index(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|c| c.name.as_str())
    }

    /// Clip `index` with its `looping` flag forced to `looping`.
    pub fn clip(&self, index: usize, looping: bool) -> Option<&CompiledClip> {
        let c = self.clips.get(index)?;
        if c.looping == looping {
            Some(c)
        } else {
            self.clips_inverted.get(index)
        }
    }
}

/// Loads runtime JSON or binary files into a [`PetuniaRig`] and requests its atlas pages (nearest sampling).
///
/// Registered for `.petunia.json`, `.petunia` and `.petunia.bin` (a bare `.bin` is left to other loaders; load such a file with a typed handle if the extension does not match); the content decides the
/// format (binary files start with the magic `PTNB`). `petunia_bake` writes `<name>.json`; load those
/// with a typed handle (`asset_server.load::<PetuniaRig>("hero.json")`), which selects this
/// loader by asset type.
#[derive(Default, TypePath)]
pub struct PetuniaRigLoader;

impl AssetLoader for PetuniaRigLoader {
    type Asset = PetuniaRig;
    type Settings = ();
    type Error = PetuniaLoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<PetuniaRig, PetuniaLoadError> {
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(PetuniaLoadError::Io)?;
        let mut rig = PetuniaRig::from_bytes(&bytes)?;
        for page in &rig.atlas.pages {
            let path = load_context
                .path()
                .resolve_embed_str(page)
                .map_err(|e| PetuniaLoadError::Format(format!("bad page path {page:?}: {e}")))?;
            let handle: Handle<Image> = load_context
                .load_builder()
                .with_settings(|s: &mut ImageLoaderSettings| {
                    s.sampler = ImageSampler::nearest();
                })
                .load(path);
            rig.pages.push(handle);
        }
        Ok(rig)
    }

    fn extensions(&self) -> &[&str] {
        &["petunia.json", "petunia", "petunia.bin"]
    }
}
