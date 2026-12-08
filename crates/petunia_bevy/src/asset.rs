//! The `PetuniaRig` asset: a compiled rig, its clips and the atlas, loaded from runtime JSON.

use std::collections::BTreeMap;
use std::fmt;

use bevy::asset::io::Reader;
use bevy::asset::{Asset, AssetLoader, LoadContext};
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use petunia_core::runtime::{CompiledClip, CompiledRig};
use petunia_core::runtime_format::{self, v1};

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

/// A loaded runtime export: compiled rig, clips, atlas and the atlas page images.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct PetuniaRig {
    pub rig: CompiledRig,
    pub clips: Vec<CompiledClip>,
    /// The same clips with `looping` inverted. Core wraps time by the clip's own flag, so
    /// `play(.., looping)` picks the variant that matches the request.
    clips_inverted: Vec<CompiledClip>,
    pub atlas: Atlas,
    /// One image per atlas page (the default skin).
    pub pages: Vec<Handle<Image>>,
    /// Alternative page images with the same layout, by skin name (see [`PetuniaRig::add_skin`]).
    pub skins: BTreeMap<String, Vec<Handle<Image>>>,
}

impl PetuniaRig {
    /// Parse runtime JSON (format v1 or v2). The page handles are left empty: the asset loader
    /// fills them in, tests and tools that never draw can leave them out.
    pub fn from_json(text: &str) -> Result<PetuniaRig, PetuniaLoadError> {
        let runtime_format::Loaded {
            rig, clips, atlas, ..
        } = runtime_format::load_file_json(text)
            .map_err(|e| PetuniaLoadError::Format(e.to_string()))?;
        let atlas = Atlas::from_v1(&atlas)?;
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
            skins: BTreeMap::new(),
        })
    }

    /// Like [`PetuniaRig::from_json`] for raw bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<PetuniaRig, PetuniaLoadError> {
        let text = std::str::from_utf8(bytes).map_err(PetuniaLoadError::Utf8)?;
        PetuniaRig::from_json(text)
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

    /// Register a skin: page images that share the atlas layout of the default pages (a palette
    /// swap or a re-skin painted on the same regions). The runtime format only carries the
    /// default skin, so alternatives are supplied by the game.
    pub fn add_skin(&mut self, name: impl Into<String>, pages: Vec<Handle<Image>>) {
        self.skins.insert(name.into(), pages);
    }

    /// Page images for `skin` (`None` or an unknown name give the default pages).
    pub fn pages_for(&self, skin: Option<&str>) -> &[Handle<Image>] {
        skin.and_then(|s| self.skins.get(s))
            .map_or(&self.pages, |p| p.as_slice())
    }
}

/// Loads runtime JSON into a [`PetuniaRig`] and requests its atlas pages (nearest sampling).
///
/// Registered for `.petunia.json` and `.petunia`. `petunia_bake` writes `<name>.json`; load those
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
        &["petunia.json", "petunia"]
    }
}
