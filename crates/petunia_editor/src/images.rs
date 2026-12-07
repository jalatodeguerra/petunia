//! Image data for sprite attachments: where the pixels come from and how big they are.
//!
//! Real assets are files under the open project folder. Generated images (the
//! demo character) live in memory until the project is saved, which writes
//! them to their asset paths. The Tauri shell serves [`ImageStore::png`]
//! bytes through a custom URI scheme, so pixels never travel as JSON.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use petunia_core::doc::Document;
use petunia_core::id::AssetId;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// An image created in code, with its asset path in the project.
#[derive(Clone, Debug)]
pub struct GeneratedImage {
    pub asset: AssetId,
    /// Relative to the project folder, `/` separators.
    pub path: String,
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Default)]
pub struct ImageStore {
    generated: BTreeMap<AssetId, GeneratedImage>,
    /// Files that belong in the project folder but have nowhere to go yet (imports into an
    /// untitled project), by project-relative path. The first save writes them.
    staged: BTreeMap<String, Vec<u8>>,
    sizes: RefCell<BTreeMap<AssetId, Option<(u32, u32)>>>,
}

/// Join `rel` onto the project `dir`, refusing absolute paths, `..` and symlinks that leave the folder.
pub fn resolve_asset(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    let p = Path::new(&rel);
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let full = dir.join(p);
    let canon = full.canonicalize().ok()?;
    let root = dir.canonicalize().ok()?;
    canon.starts_with(root).then_some(canon)
}

/// Width and height from a PNG's IHDR chunk.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes[..8] != PNG_MAGIC {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

impl ImageStore {
    pub fn new(generated: Vec<GeneratedImage>) -> Self {
        Self {
            generated: generated.into_iter().map(|g| (g.asset, g)).collect(),
            staged: BTreeMap::new(),
            sizes: RefCell::default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.generated.is_empty()
    }

    /// Pixel size of an asset image, cached. `None` when it is missing or not a PNG.
    pub fn size(&self, doc: &Document, dir: Option<&Path>, id: AssetId) -> Option<(u32, u32)> {
        if let Some(g) = self.generated.get(&id) {
            return Some((g.width, g.height));
        }
        if let Some(s) = self.sizes.borrow().get(&id) {
            return *s;
        }
        let size = match doc.assets.get(&id).and_then(|a| self.staged.get(&a.path)) {
            Some(bytes) => png_size(bytes),
            None => self.read_header(doc, dir, id),
        };
        self.sizes.borrow_mut().insert(id, size);
        size
    }

    fn read_header(&self, doc: &Document, dir: Option<&Path>, id: AssetId) -> Option<(u32, u32)> {
        use std::io::Read;
        let path = resolve_asset(dir?, &doc.assets.get(&id)?.path)?;
        let mut buf = [0u8; 24];
        std::fs::File::open(path).ok()?.read_exact(&mut buf).ok()?;
        png_size(&buf)
    }

    /// The PNG file bytes of an asset, if it is a PNG inside the project folder (or generated).
    pub fn png(&self, doc: &Document, dir: Option<&Path>, id: AssetId) -> Option<Vec<u8>> {
        if let Some(g) = self.generated.get(&id) {
            return Some(g.png.clone());
        }
        if let Some(bytes) = doc.assets.get(&id).and_then(|a| self.staged.get(&a.path)) {
            return png_size(bytes).map(|_| bytes.clone());
        }
        let path = resolve_asset(dir?, &doc.assets.get(&id)?.path)?;
        let bytes = std::fs::read(path).ok()?;
        png_size(&bytes).map(|_| bytes)
    }

    /// Keep `bytes` in memory for project-relative `path` until the project has a folder.
    pub fn stage(&mut self, path: &str, bytes: Vec<u8>) {
        self.staged.insert(path.to_string(), bytes);
        self.clear_cache();
    }

    pub fn staged_paths(&self) -> impl Iterator<Item = &str> {
        self.staged.keys().map(String::as_str)
    }

    /// The bytes of any project file: staged, generated or on disk under `dir`.
    pub fn read_path(&self, dir: Option<&Path>, rel: &str) -> Option<Vec<u8>> {
        if let Some(b) = self.staged.get(rel) {
            return Some(b.clone());
        }
        if let Some(g) = self.generated.values().find(|g| g.path == rel) {
            return Some(g.png.clone());
        }
        std::fs::read(resolve_asset(dir?, rel)?).ok()
    }

    /// Write every staged file under `dir`, overwriting. With `forget`, drop them afterwards
    /// (they are on disk now).
    pub fn write_staged(&mut self, dir: &Path, forget: bool) -> std::io::Result<()> {
        for (rel, bytes) in &self.staged {
            let p = Path::new(rel);
            if p.components().any(|c| !matches!(c, Component::Normal(_))) {
                continue;
            }
            let full = dir.join(p);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(full, bytes)?;
        }
        if forget {
            self.staged.clear();
            self.clear_cache();
        }
        Ok(())
    }

    /// Drop staged files that were written to the project folder.
    pub fn clear_staged(&mut self) {
        self.staged.clear();
        self.clear_cache();
    }

    /// Forget cached sizes (after the project folder changed).
    pub fn clear_cache(&self) {
        self.sizes.borrow_mut().clear();
    }

    /// Write generated images that are missing on disk under `dir`, so the saved project loads cleanly.
    pub fn write_generated(&self, doc: &Document, dir: &Path) -> std::io::Result<()> {
        for g in self.generated.values() {
            // Only images the document still references.
            let Some(a) = doc.assets.get(&g.asset) else {
                continue;
            };
            let rel = a.path.replace('\\', "/");
            let p = Path::new(&rel);
            if p.components().any(|c| !matches!(c, Component::Normal(_))) {
                continue;
            }
            let full = dir.join(p);
            if full.exists() {
                continue;
            }
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(full, &g.png)?;
        }
        Ok(())
    }
}

/// Encode RGBA8 pixels (straight alpha, row-major) as a PNG.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut w) = enc.write_header() {
        let _ = w.write_image_data(rgba);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use petunia_core::doc::{AssetRef, ProjectSettings};

    #[test]
    fn png_roundtrip_size() {
        let px = vec![255u8; 3 * 2 * 4];
        let bytes = encode_png(3, 2, &px);
        assert_eq!(png_size(&bytes), Some((3, 2)));
        assert_eq!(png_size(b"not a png at all, really not"), None);
    }

    #[test]
    fn resolve_refuses_escapes() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.png"), b"x").unwrap();
        assert!(resolve_asset(d.path(), "a.png").is_some());
        assert!(resolve_asset(d.path(), "../a.png").is_none());
        assert!(resolve_asset(d.path(), "/etc/passwd").is_none());
        assert!(resolve_asset(d.path(), "missing.png").is_none());
    }

    #[test]
    fn serves_project_files_and_generated_images() {
        let d = tempfile::tempdir().unwrap();
        let file = encode_png(4, 5, &[0u8; 4 * 5 * 4]);
        std::fs::create_dir_all(d.path().join("assets")).unwrap();
        std::fs::write(d.path().join("assets/a.png"), &file).unwrap();
        let (a, g) = (AssetId::from_u64(1), AssetId::from_u64(2));
        let mut doc = Document::new(ProjectSettings::default());
        doc.assets.insert(
            a,
            AssetRef {
                path: "assets/a.png".into(),
            },
        );
        doc.assets.insert(
            g,
            AssetRef {
                path: "assets/gen.png".into(),
            },
        );
        let gen_png = encode_png(2, 2, &[0u8; 16]);
        let store = ImageStore::new(vec![GeneratedImage {
            asset: g,
            path: "assets/gen.png".into(),
            png: gen_png.clone(),
            width: 2,
            height: 2,
        }]);
        assert_eq!(store.size(&doc, Some(d.path()), a), Some((4, 5)));
        assert_eq!(store.png(&doc, Some(d.path()), a), Some(file));
        assert_eq!(store.size(&doc, None, g), Some((2, 2)));
        assert_eq!(store.png(&doc, None, g), Some(gen_png.clone()));
        // Saving materializes the generated file.
        store.write_generated(&doc, d.path()).unwrap();
        assert_eq!(
            std::fs::read(d.path().join("assets/gen.png")).unwrap(),
            gen_png
        );
        // An unknown asset has no pixels.
        assert_eq!(store.size(&doc, None, AssetId::from_u64(9)), None);
    }
}
