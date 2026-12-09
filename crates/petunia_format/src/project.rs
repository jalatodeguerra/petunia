//! Project folder load/save (design section 9).
//!
//! ```text
//! my_character/
//! ├── project.ron                    (schema_version, settings, assets)
//! ├── skeletons/<slug>-<8hex>.ron    (schema_version, id, skeleton)
//! ├── clips/<slug>-<8hex>.ron        (schema_version, id, clip)
//! ├── assets/...                     user art; not touched by save
//! │   └── images/<layer>/<16hex>.png drawn cels, one PNG each (see [`crate::image_png`])
//! └── .petunia/                      per-user state, journal, blobs
//! ```
//!
//! **Raster images.** Each drawn cel is one PNG at `assets/images/<layer>/<16-hex-id>.png`, where
//! `<layer>` is the slug of the name of the layer whose cel shows it (`unassigned` when no
//! cel does). The PNG covers the image's tile box and carries its ID and tile origin in `tEXt`
//! chunks (see [`crate::image_png`]). Older projects stored images as
//! `assets/images/<16-hex-id>.ron` (tiles as hex); those still load and are replaced by PNGs
//! on the next save.
//!
//! File names are never authoritative: the loader scans the directories and
//! reads IDs from inside each file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use petunia_core::doc::validate::{Problem, check_document};
use petunia_core::doc::{
    AssetRef, Document, ProjectSettings, RasterImage, SCHEMA_VERSION, TILE_SIZE, TileCoord,
    TileData,
};
use petunia_core::id::*;
use petunia_core::{clip::AnimationClip, skeleton::Skeleton};
use serde::{Deserialize, Serialize};

use crate::error::FormatError;
use crate::hash::Fnv64;
use crate::image_png::{Decoded, decode_image_png, encode_image_png};
use crate::migrate::{FileKind, MIGRATIONS, Versioned, parse_versioned};
use crate::ron_io::to_canonical_string;

pub const PROJECT_FILE: &str = "project.ron";
pub const SKELETON_DIR: &str = "skeletons";
pub const CLIP_DIR: &str = "clips";
pub const IMAGE_DIR: &str = "assets/images";
pub const LOCAL_DIR: &str = ".petunia";

// ---------------------------------------------------------------------------
// File DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    schema_version: u32,
    settings: ProjectSettings,
    #[serde(default)]
    assets: BTreeMap<AssetId, AssetRef>,
}

#[derive(Serialize, Deserialize)]
struct SkeletonFile {
    schema_version: u32,
    id: SkeletonId,
    skeleton: Skeleton,
}

#[derive(Serialize, Deserialize)]
struct ClipFile {
    schema_version: u32,
    id: ClipId,
    clip: AnimationClip,
}

#[derive(Serialize, Deserialize)]
struct TileEntry {
    x: i32,
    y: i32,
    /// Lowercase hex RGBA8; empty = fully transparent.
    data: String,
}

#[derive(Serialize, Deserialize)]
struct ImageFile {
    schema_version: u32,
    id: ImageId,
    #[serde(default)]
    tiles: Vec<TileEntry>,
}

/// Parse helpers exposed for fuzz tests and tooling. They never panic.
pub fn parse_project_file(text: &str) -> Result<(), String> {
    parse_versioned::<ProjectFile>(FileKind::Project, text, SCHEMA_VERSION, MIGRATIONS).map(|_| ())
}
pub fn parse_skeleton_file(text: &str) -> Result<(), String> {
    parse_versioned::<SkeletonFile>(FileKind::Skeleton, text, SCHEMA_VERSION, MIGRATIONS)
        .map(|_| ())
}
pub fn parse_clip_file(text: &str) -> Result<(), String> {
    parse_versioned::<ClipFile>(FileKind::Clip, text, SCHEMA_VERSION, MIGRATIONS).map(|_| ())
}
pub fn parse_image_file(text: &str) -> Result<(), String> {
    parse_versioned::<ImageFile>(FileKind::Image, text, SCHEMA_VERSION, MIGRATIONS).map(|_| ())
}

// ---------------------------------------------------------------------------
// Slugs and names
// ---------------------------------------------------------------------------

const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    "clock$",
];
const MAX_SLUG: usize = 48;

/// Lowercase-ASCII file-name slug that is safe on every platform.
/// ASCII letters and digits are kept (lowercased), `-` and `_` are kept, any
/// other character (spaces, punctuation, non-ASCII) becomes `_`. Empty
/// becomes `unnamed`; Windows reserved device names get a `_` suffix.
pub fn slugify(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '-' | '_' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            _ => '_',
        })
        .take(MAX_SLUG)
        .collect();
    // Trailing '.'/' ' cannot occur (mapped to '_'), but keep the invariant explicit.
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    if s.is_empty() {
        return "unnamed".into();
    }
    if RESERVED.contains(&s.as_str()) {
        s.push('_');
    }
    s
}

fn file_stem<I: Id>(name: &str, id: I) -> String {
    format!("{}-{}", slugify(name), id.short_hex())
}

fn full_hex<I: Id>(id: I) -> String {
    format!("{:016x}", id.raw().get())
}

// ---------------------------------------------------------------------------
// Asset paths
// ---------------------------------------------------------------------------

/// Normalize an asset path to `/` separators.
pub fn normalize_asset_path(p: &str) -> String {
    p.replace('\\', "/")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AssetPathStatus {
    Ok,
    /// Path leaves the project folder or is absolute.
    Escapes,
    Missing,
    /// Same file exists with different case; carries the real relative path.
    CaseMismatch(String),
}

pub(crate) fn check_asset_path(project_dir: &Path, rel: &str) -> AssetPathStatus {
    if rel.starts_with('/') || rel.contains(':') {
        return AssetPathStatus::Escapes;
    }
    let mut cur = project_dir.to_path_buf();
    let mut actual: Vec<String> = Vec::new();
    let mut mismatch = false;
    for comp in rel.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return AssetPathStatus::Escapes;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            return AssetPathStatus::Missing;
        };
        let mut exact = false;
        let mut folded: Option<String> = None;
        for entry in rd.flatten() {
            let n = entry.file_name().to_string_lossy().into_owned();
            if n == comp {
                exact = true;
                break;
            }
            if folded.is_none() && n.to_lowercase() == comp.to_lowercase() {
                folded = Some(n);
            }
        }
        let name = if exact {
            comp.to_string()
        } else if let Some(n) = folded {
            mismatch = true;
            n
        } else {
            return AssetPathStatus::Missing;
        };
        cur.push(&name);
        actual.push(name);
    }
    if mismatch {
        AssetPathStatus::CaseMismatch(actual.join("/"))
    } else {
        AssetPathStatus::Ok
    }
}

// ---------------------------------------------------------------------------
// Load
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoadIssueKind {
    Io,
    Parse,
    DuplicateId,
    /// A bone/slot/skin/group/constraint ID appears in two skeleton files.
    DuplicateInnerId,
    NewerSchema,
    Migrated,
    AssetCase,
    AssetMissing,
    AssetPath,
    BadTile,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LoadIssue {
    pub kind: LoadIssueKind,
    /// Project-relative file the issue is about, if any.
    pub file: Option<String>,
    pub message: String,
}

impl std::fmt::Display for LoadIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.file {
            Some(file) => write!(f, "{file}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LoadReport {
    /// Problems found while reading files (parse errors, duplicates, assets).
    pub issues: Vec<LoadIssue>,
    /// Structural problems from `petunia_core::doc::validate::check_document`
    /// (empty when validation was not requested).
    pub validation: Vec<Problem>,
    /// Set when saving would be unsafe: a newer schema, or an unreadable `project.ron`.
    pub read_only: Option<String>,
    /// At least one file was migrated from an older schema in memory.
    pub migrated: bool,
}

impl LoadReport {
    pub fn has_kind(&self, kind: LoadIssueKind) -> bool {
        self.issues.iter().any(|i| i.kind == kind)
    }
}

#[derive(Debug)]
pub struct LoadedProject {
    pub doc: Document,
    pub report: LoadReport,
}

#[derive(Clone, Copy, Debug)]
pub struct LoadOptions {
    /// Run `check_document` and put its problems in the report.
    pub validate: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self { validate: true }
    }
}

/// Load and validate a project folder. Never refuses on damaged content.
pub fn load_project(dir: &Path) -> Result<LoadedProject, FormatError> {
    load_project_with(dir, LoadOptions::default())
}

/// Load without running `check_document`.
pub fn load_project_raw(dir: &Path) -> Result<LoadedProject, FormatError> {
    load_project_with(dir, LoadOptions { validate: false })
}

fn list_ron(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".ron"))
        .collect();
    v.sort();
    v
}

struct Ctx<'a> {
    dir: &'a Path,
    report: LoadReport,
}

impl Ctx<'_> {
    fn issue(&mut self, kind: LoadIssueKind, file: Option<&str>, message: String) {
        self.report.issues.push(LoadIssue {
            kind,
            file: file.map(str::to_string),
            message,
        });
    }

    /// Read + parse one file; records issues and returns `None` when unusable.
    fn read<T: serde::de::DeserializeOwned>(
        &mut self,
        kind: FileKind,
        rel: &str,
    ) -> Option<Versioned<T>> {
        let path = self.dir.join(rel);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.issue(LoadIssueKind::Io, Some(rel), format!("cannot read: {e}"));
                return None;
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(_) => {
                self.issue(
                    LoadIssueKind::Parse,
                    Some(rel),
                    "not valid UTF-8; file skipped".into(),
                );
                return None;
            }
        };
        match parse_versioned::<T>(kind, &text, SCHEMA_VERSION, MIGRATIONS) {
            Ok(v) => {
                if v.newer {
                    let msg = format!(
                        "written by a newer editor (schema v{}, this build reads v{SCHEMA_VERSION})",
                        v.found
                    );
                    self.issue(LoadIssueKind::NewerSchema, Some(rel), msg.clone());
                    self.report.read_only.get_or_insert(format!("{rel}: {msg}"));
                }
                if v.migrated {
                    self.report.migrated = true;
                    self.issue(
                        LoadIssueKind::Migrated,
                        Some(rel),
                        format!(
                            "migrated in memory from schema v{} to v{SCHEMA_VERSION}",
                            v.found
                        ),
                    );
                }
                Some(v)
            }
            Err(e) => {
                self.issue(
                    LoadIssueKind::Parse,
                    Some(rel),
                    format!("parse error, file skipped: {e}"),
                );
                None
            }
        }
    }
}

pub fn load_project_with(dir: &Path, opts: LoadOptions) -> Result<LoadedProject, FormatError> {
    if !dir.is_dir() {
        return Err(FormatError::NotAProject(dir.to_path_buf()));
    }
    let mut cx = Ctx {
        dir,
        report: LoadReport::default(),
    };

    // project.ron
    let mut doc = Document::new(ProjectSettings::default());
    match cx.read::<ProjectFile>(FileKind::Project, PROJECT_FILE) {
        Some(v) => {
            doc.schema_version = if v.migrated { SCHEMA_VERSION } else { v.found };
            doc.settings = v.value.settings;
            doc.assets = v.value.assets;
        }
        None => {
            cx.report.read_only.get_or_insert(format!(
                "{PROJECT_FILE} is missing or unreadable; defaults used"
            ));
        }
    }

    // skeletons
    let mut sk_files: BTreeMap<SkeletonId, String> = BTreeMap::new();
    let mut inner: BTreeMap<u64, (String, &'static str)> = BTreeMap::new();
    for name in list_ron(&dir.join(SKELETON_DIR)) {
        let rel = format!("{SKELETON_DIR}/{name}");
        let Some(v) = cx.read::<SkeletonFile>(FileKind::Skeleton, &rel) else {
            continue;
        };
        let f = v.value;
        if let Some(first) = sk_files.get(&f.id) {
            let msg = format!(
                "duplicate skeleton id {}: already defined in {first}; this file was skipped",
                f.id
            );
            cx.issue(LoadIssueKind::DuplicateId, Some(&rel), msg);
            continue;
        }
        collect_inner_ids(&mut cx, &rel, &f.skeleton, &mut inner);
        sk_files.insert(f.id, rel);
        doc.skeletons.insert(f.id, f.skeleton);
    }

    // clips
    let mut clip_files: BTreeMap<ClipId, String> = BTreeMap::new();
    for name in list_ron(&dir.join(CLIP_DIR)) {
        let rel = format!("{CLIP_DIR}/{name}");
        let Some(v) = cx.read::<ClipFile>(FileKind::Clip, &rel) else {
            continue;
        };
        let f = v.value;
        if let Some(first) = clip_files.get(&f.id) {
            let msg = format!(
                "duplicate clip id {}: already defined in {first}; this file was skipped",
                f.id
            );
            cx.issue(LoadIssueKind::DuplicateId, Some(&rel), msg);
            continue;
        }
        clip_files.insert(f.id, rel);
        doc.clips.insert(f.id, f.clip);
    }

    // images
    let mut img_files: BTreeMap<ImageId, String> = BTreeMap::new();
    for name in list_ron(&dir.join(IMAGE_DIR)) {
        let rel = format!("{IMAGE_DIR}/{name}");
        let Some(v) = cx.read::<ImageFile>(FileKind::Image, &rel) else {
            continue;
        };
        let f = v.value;
        if let Some(first) = img_files.get(&f.id) {
            let msg = format!(
                "duplicate image id {}: already defined in {first}; this file was skipped",
                f.id
            );
            cx.issue(LoadIssueKind::DuplicateId, Some(&rel), msg);
            continue;
        }
        let image = decode_image(&mut cx, &rel, f.tiles);
        img_files.insert(f.id, rel);
        doc.images.insert(f.id, image);
    }

    for rel in list_image_pngs(dir) {
        let path = dir.join(&rel);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                cx.issue(LoadIssueKind::Io, Some(&rel), format!("cannot read: {e}"));
                continue;
            }
        };
        match decode_image_png(&bytes) {
            Ok(Decoded::Foreign) => {}
            Ok(Decoded::Image(id, image)) => {
                if let Some(first) = img_files.get(&id) {
                    if first.ends_with(".ron") {
                        // A PNG is the current format and wins over a legacy RON file with the
                        // same id; the stale RON is removed on the next save.
                    } else {
                        let msg = format!(
                            "duplicate image id {id}: already defined in {first}; this file was skipped"
                        );
                        cx.issue(LoadIssueKind::DuplicateId, Some(&rel), msg);
                        continue;
                    }
                }
                img_files.insert(id, rel);
                doc.images.insert(id, image);
            }
            Err(e) => cx.issue(
                LoadIssueKind::BadTile,
                Some(&rel),
                format!("drawn image PNG is damaged ({e}); skipped"),
            ),
        }
    }

    // asset paths
    let ids: Vec<AssetId> = doc.assets.keys().copied().collect();
    for id in ids {
        let norm = normalize_asset_path(&doc.assets[&id].path);
        match check_asset_path(dir, &norm) {
            AssetPathStatus::Ok => {}
            AssetPathStatus::Escapes => cx.issue(
                LoadIssueKind::AssetPath,
                Some(PROJECT_FILE),
                format!("asset {id}: path {norm:?} is absolute or leaves the project folder"),
            ),
            AssetPathStatus::Missing => cx.issue(
                LoadIssueKind::AssetMissing,
                Some(PROJECT_FILE),
                format!("asset {id}: file {norm:?} does not exist"),
            ),
            AssetPathStatus::CaseMismatch(actual) => cx.issue(
                LoadIssueKind::AssetCase,
                Some(PROJECT_FILE),
                format!(
                    "asset {id}: path {norm:?} differs in case from the file on disk ({actual:?})"
                ),
            ),
        }
        doc.assets.get_mut(&id).expect("id from keys").path = norm;
    }

    let mut report = cx.report;
    if opts.validate {
        report.validation = check_document(&doc);
    }
    Ok(LoadedProject { doc, report })
}

fn collect_inner_ids(
    cx: &mut Ctx<'_>,
    rel: &str,
    sk: &Skeleton,
    seen: &mut BTreeMap<u64, (String, &'static str)>,
) {
    let mut all: Vec<(u64, &'static str)> = Vec::new();
    all.extend(sk.bones.keys().map(|k| (k.raw().get(), "bone")));
    all.extend(sk.slots.keys().map(|k| (k.raw().get(), "slot")));
    all.extend(sk.skins.keys().map(|k| (k.raw().get(), "skin")));
    all.extend(
        sk.layer_groups
            .keys()
            .map(|k| (k.raw().get(), "layer group")),
    );
    all.extend(sk.constraints.keys().map(|k| (k.raw().get(), "constraint")));
    for (raw, what) in all {
        match seen.get(&raw) {
            Some((first, _)) if first != rel => {
                let msg = format!("{what} id {raw:016x} also appears in {first}");
                cx.issue(LoadIssueKind::DuplicateInnerId, Some(rel), msg);
            }
            Some(_) => {}
            None => {
                seen.insert(raw, (rel.to_string(), what));
            }
        }
    }
}

fn decode_image(cx: &mut Ctx<'_>, rel: &str, tiles: Vec<TileEntry>) -> RasterImage {
    let mut image = RasterImage::default();
    for t in tiles {
        let coord = TileCoord { x: t.x, y: t.y };
        let data = if t.data.is_empty() {
            Some(TileData::transparent())
        } else {
            decode_hex(&t.data)
                .filter(|b| b.len() == TileData::BYTES)
                .map(TileData)
        };
        match data {
            Some(d) => {
                if image.tiles.insert(coord, d).is_some() {
                    cx.issue(
                        LoadIssueKind::BadTile,
                        Some(rel),
                        format!("tile ({}, {}) listed twice; last wins", t.x, t.y),
                    );
                }
            }
            None => cx.issue(
                LoadIssueKind::BadTile,
                Some(rel),
                format!(
                    "tile ({}, {}) has invalid data (expected {} bytes of hex); skipped",
                    t.x,
                    t.y,
                    TILE_SIZE * TILE_SIZE * 4
                ),
            ),
        }
    }
    image
}

pub(crate) fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let nib = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    b.chunks(2)
        .map(|p| Some(nib(p[0])? << 4 | nib(p[1])?))
        .collect()
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct SaveReport {
    /// Project-relative files whose content changed on disk.
    pub written: Vec<String>,
    /// Stale skeleton/clip/image files removed.
    pub removed: Vec<String>,
    /// Fingerprint of the saved files; the journal header stores it.
    pub project_hash: u64,
    /// Drawn images that could not be saved (the rest of the project was); their files on disk
    /// are left as they are.
    pub problems: Vec<String>,
}

/// Render the full set of project files, `(relative path, bytes)`, sorted by path.
pub fn render_project(doc: &Document) -> Result<Vec<(String, String)>, FormatError> {
    let ser = |r: Result<String, String>| r.map_err(FormatError::Serialize);
    let mut files: Vec<(String, String)> = Vec::new();

    let mut assets = doc.assets.clone();
    for a in assets.values_mut() {
        a.path = normalize_asset_path(&a.path);
    }
    files.push((
        PROJECT_FILE.into(),
        ser(to_canonical_string(&ProjectFile {
            schema_version: doc.schema_version,
            settings: doc.settings.clone(),
            assets,
        }))?,
    ));

    let mut used: BTreeMap<String, ()> = BTreeMap::new();
    let mut unique = |dir: &str, stem: String, full: String| -> String {
        let mut rel = format!("{dir}/{stem}.ron");
        if used.insert(rel.to_lowercase(), ()).is_some() {
            rel = format!("{dir}/{full}.ron");
            used.insert(rel.to_lowercase(), ());
        }
        rel
    };

    for (id, sk) in &doc.skeletons {
        let rel = unique(
            SKELETON_DIR,
            file_stem(&sk.name, *id),
            format!("{}-{}", slugify(&sk.name), full_hex(*id)),
        );
        let f = SkeletonFile {
            schema_version: doc.schema_version,
            id: *id,
            skeleton: sk.clone(),
        };
        files.push((rel, ser(to_canonical_string(&f))?));
    }
    for (id, clip) in &doc.clips {
        let rel = unique(
            CLIP_DIR,
            file_stem(&clip.name, *id),
            format!("{}-{}", slugify(&clip.name), full_hex(*id)),
        );
        let f = ClipFile {
            schema_version: doc.schema_version,
            id: *id,
            clip: clip.clone(),
        };
        files.push((rel, ser(to_canonical_string(&f))?));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Project-relative folder (under [`IMAGE_DIR`]) of every drawn image: the slug of the name of the
/// first layer (in ID order) whose cel shows it.
fn image_folders(doc: &Document) -> BTreeMap<ImageId, String> {
    use petunia_core::skeleton::{Attachment, CelSource};
    let mut out = BTreeMap::new();
    for sk in doc.skeletons.values() {
        for skin in sk.skins.values() {
            for ((slot, _), att) in &skin.attachments {
                let Attachment::Sequence { cels, .. } = att else {
                    continue;
                };
                let name = sk.slots.get(slot).map(|s| s.name.as_str()).unwrap_or("");
                for cel in cels.values() {
                    if let CelSource::Raster(img) = cel.source {
                        out.entry(img).or_insert_with(|| slugify(name));
                    }
                }
            }
        }
    }
    out
}

/// The PNG files of every drawn image, `(relative path, bytes)`, sorted by path.
pub fn render_images(doc: &Document) -> Result<Vec<(String, Vec<u8>)>, FormatError> {
    let (out, failed) = render_images_lenient(doc);
    match failed.into_iter().next() {
        Some((_, why)) => Err(FormatError::Serialize(why)),
        None => Ok(out),
    }
}

/// Like [`render_images`], but an image that cannot be encoded is reported in the second list
/// (`(id, why)`) instead of failing the rest.
type RenderedImages = (Vec<(String, Vec<u8>)>, Vec<(ImageId, String)>);

fn render_images_lenient(doc: &Document) -> RenderedImages {
    let folders = image_folders(doc);
    let mut out = Vec::new();
    let mut failed = Vec::new();
    for (id, img) in &doc.images {
        let folder = folders.get(id).map(String::as_str).unwrap_or("unassigned");
        let rel = format!("{IMAGE_DIR}/{folder}/{}.png", full_hex(*id));
        match encode_image_png(*id, img) {
            Ok(bytes) => out.push((rel, bytes)),
            Err(why) => failed.push((*id, why)),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (out, failed)
}

/// Every `.png` under `assets/images` (at most two folder levels), project-relative, sorted.
fn list_image_pngs(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, rel: &str, depth: u32, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(base.join(rel)) else {
            return;
        };
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let Ok(t) = e.file_type() else { continue };
            let child = format!("{rel}/{name}");
            if t.is_file() && name.ends_with(".png") {
                out.push(child);
            } else if t.is_dir() && depth < 2 {
                walk(base, &child, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, IMAGE_DIR, 0, &mut out);
    out.sort();
    out
}

/// `<IMAGE_DIR>/<slug>/<16hex>.png` where the name is the embedded id.
fn is_canonical_image_path(rel: &str, id: u64) -> bool {
    let Some(rest) = rel
        .strip_prefix(IMAGE_DIR)
        .and_then(|r| r.strip_prefix('/'))
    else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(folder), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !folder.is_empty() && name == format!("{id:016x}.png")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FormatError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| FormatError::io(parent, e))?;
    }
    let tmp = path.with_extension("ron.tmp");
    fs::write(&tmp, bytes).map_err(|e| FormatError::io(&tmp, e))?;
    fs::rename(&tmp, path).map_err(|e| FormatError::io(path, e))
}

/// One skeleton/clip/image file found on disk during the save pre-flight.
enum DiskFile {
    /// Parses at the current schema; carries the ID stored inside.
    Usable(u64),
    /// Unreadable, fails to parse, or written by a newer schema. Never
    /// overwritten and never deleted.
    Unusable(String),
}

fn probe_disk_file(dir: &Path, rel: &str, kind: FileKind) -> DiskFile {
    let Ok(text) = fs::read_to_string(dir.join(rel)) else {
        return DiskFile::Unusable("unreadable".into());
    };
    fn go<T: serde::de::DeserializeOwned, F: Fn(&T) -> u64>(
        kind: FileKind,
        text: &str,
        id: F,
    ) -> DiskFile {
        match parse_versioned::<T>(kind, text, SCHEMA_VERSION, MIGRATIONS) {
            Ok(v) if v.newer => DiskFile::Unusable(format!("newer schema v{}", v.found)),
            Ok(v) => DiskFile::Usable(id(&v.value)),
            Err(e) => DiskFile::Unusable(format!("parse error: {e}")),
        }
    }
    match kind {
        FileKind::Skeleton => go::<SkeletonFile, _>(kind, &text, |f| f.id.raw().get()),
        FileKind::Clip => go::<ClipFile, _>(kind, &text, |f| f.id.raw().get()),
        FileKind::Image => go::<ImageFile, _>(kind, &text, |f| f.id.raw().get()),
        FileKind::Project => DiskFile::Unusable("not an entity file".into()),
    }
}

const ENTITY_DIRS: [(&str, FileKind); 3] = [
    (SKELETON_DIR, FileKind::Skeleton),
    (CLIP_DIR, FileKind::Clip),
    (IMAGE_DIR, FileKind::Image),
];

/// Scan the entity folders: `(rel, probe result)` for every `.ron` file.
fn scan_entity_files(dir: &Path) -> Vec<(String, DiskFile)> {
    let mut out = Vec::new();
    for (sub, kind) in ENTITY_DIRS {
        for name in list_ron(&dir.join(sub)) {
            let rel = format!("{sub}/{name}");
            let d = probe_disk_file(dir, &rel, kind);
            out.push((rel, d));
        }
    }
    out.extend(scan_image_pngs(dir));
    out
}

/// Probe every PNG under the image folder: ours and fully decodable (`Usable(id)`), damaged in
/// any way, header or pixels (`Unusable`, never deleted); a PNG that is not ours is left out
/// entirely.
fn scan_image_pngs(dir: &Path) -> Vec<(String, DiskFile)> {
    let mut out = Vec::new();
    for rel in list_image_pngs(dir) {
        match fs::read(dir.join(&rel)) {
            Ok(bytes) => match decode_image_png(&bytes) {
                Ok(Decoded::Image(id, _)) => out.push((rel, DiskFile::Usable(id.raw().get()))),
                Ok(Decoded::Foreign) => {}
                Err(e) => out.push((rel, DiskFile::Unusable(format!("damaged PNG: {e}")))),
            },
            Err(_) => out.push((rel, DiskFile::Unusable("unreadable".into()))),
        }
    }
    out
}

/// Files that share an ID, grouped: `(sub dir, id, files)`.
fn duplicate_groups(scan: &[(String, DiskFile)]) -> Vec<Vec<String>> {
    let mut by_id: BTreeMap<(String, u64), Vec<String>> = BTreeMap::new();
    for (rel, d) in scan {
        if let DiskFile::Usable(id) = d {
            // PNGs of one image id clash wherever they sit; a PNG and a legacy RON do not (the
            // PNG wins on load and the RON is stale).
            let sub = if rel.ends_with(".png") {
                "png".to_string()
            } else {
                rel.rsplit_once('/').map(|x| x.0).unwrap_or("").to_string()
            };
            by_id.entry((sub, *id)).or_default().push(rel.clone());
        }
    }
    by_id.into_values().filter(|v| v.len() > 1).collect()
}

/// Resolve a duplicate-ID conflict by setting one of the files aside. The
/// file `rel` (project-relative, e.g. `skeletons/hero-1a2b3c4d.ron`) must
/// currently share its ID with at least one other file; it is renamed to
/// `<name>.ron.discarded` (or `.png.discarded` for a drawn-image PNG; never deleted, so nothing is lost; the user can
/// merge it by hand or delete it) and the remaining file keeps the ID.
/// Returns the new project-relative path. Call this for every file the user
/// does not want to keep, then `save_project` works again.
pub fn discard_duplicate_file(dir: &Path, rel: &str) -> Result<String, FormatError> {
    if rel.contains("..")
        || rel.contains('\\')
        || !(rel.ends_with(".ron") || (rel.ends_with(".png") && rel.starts_with(IMAGE_DIR)))
    {
        return Err(FormatError::Refused(format!(
            "{rel}: not a project entity file"
        )));
    }
    let scan = scan_entity_files(dir);
    let dup = duplicate_groups(&scan)
        .into_iter()
        .any(|g| g.iter().any(|r| r == rel));
    if !dup {
        return Err(FormatError::Refused(format!(
            "{rel} does not share its ID with another file"
        )));
    }
    let mut target = format!("{rel}.discarded");
    let mut n = 1;
    while dir.join(&target).exists() {
        n += 1;
        target = format!("{rel}.discarded{n}");
    }
    let (from, to) = (dir.join(rel), dir.join(&target));
    fs::rename(&from, &to).map_err(|e| FormatError::io(&from, e))?;
    Ok(target)
}

/// Write the whole project. Files that already hold the right bytes are not
/// rewritten. Any journal for this project is truncated, since it described
/// the previous files.
///
/// Safety checks (all done before anything is written, based on what is on
/// disk, so they hold whether or not the document came from a load):
/// * `project.ron` exists but does not parse (e.g. Git conflict markers) or
///   has a newer schema: refused, the file is never overwritten.
/// * Two skeleton/clip/image files share an ID (a merge duplicate): refused
///   until the user resolves it with [`discard_duplicate_file`].
/// * A skeleton/clip/image file that would be overwritten fails to parse or
///   has a newer schema: refused.
///
/// Stale files are removed only when they parse at the current schema, are
/// the sole file holding their ID, and are not the target of this save. A
/// file that fails to parse, has a newer schema, or is an unresolved
/// duplicate is never deleted. A new project in an empty folder passes all
/// checks.
pub fn save_project(doc: &Document, dir: &Path) -> Result<SaveReport, FormatError> {
    if doc.schema_version != SCHEMA_VERSION {
        return Err(FormatError::Refused(format!(
            "document has schema version {} but this build writes {SCHEMA_VERSION}",
            doc.schema_version
        )));
    }
    let files = render_project(doc)?;

    // Pre-flight.
    if let Ok(text) = fs::read_to_string(dir.join(PROJECT_FILE)) {
        match parse_versioned::<ProjectFile>(FileKind::Project, &text, SCHEMA_VERSION, MIGRATIONS) {
            Ok(v) if v.newer => {
                return Err(FormatError::Refused(format!(
                    "{PROJECT_FILE} was written by a newer editor (schema v{}); not overwriting",
                    v.found
                )));
            }
            Ok(_) => {}
            Err(e) => {
                return Err(FormatError::Refused(format!(
                    "{PROJECT_FILE} does not parse ({e}); not overwriting. Fix or restore it first"
                )));
            }
        }
    } else if dir.join(PROJECT_FILE).exists() {
        return Err(FormatError::Refused(format!(
            "{PROJECT_FILE} is unreadable; not overwriting"
        )));
    }
    let scan = scan_entity_files(dir);
    let dups = duplicate_groups(&scan);
    if !dups.is_empty() {
        let list: Vec<String> = dups.iter().map(|g| g.join(" = ")).collect();
        return Err(FormatError::Refused(format!(
            "duplicate IDs must be resolved first (use discard_duplicate_file): {}",
            list.join("; ")
        )));
    }
    let (image_files, failed_images) = render_images_lenient(doc);
    for (rel, d) in &scan {
        if let DiskFile::Unusable(why) = d
            && (files.iter().any(|(r, _)| r == rel) || image_files.iter().any(|(r, _)| r == rel))
        {
            return Err(FormatError::Refused(format!(
                "{rel} ({why}) would be overwritten; not overwriting"
            )));
        }
    }

    fs::create_dir_all(dir).map_err(|e| FormatError::io(dir, e))?;
    let mut report = SaveReport::default();
    for (id, why) in &failed_images {
        report
            .problems
            .push(format!("drawn image {id} was not saved: {why}"));
    }
    let failed_ids: BTreeSet<u64> = failed_images.iter().map(|(id, _)| id.raw().get()).collect();
    for (rel, text) in &files {
        let path = dir.join(rel);
        if fs::read(&path)
            .map(|old| old == text.as_bytes())
            .unwrap_or(false)
        {
            continue;
        }
        write_atomic(&path, text.as_bytes())?;
        report.written.push(rel.clone());
    }
    let images = image_files;
    for (rel, bytes) in &images {
        let path = dir.join(rel);
        if fs::read(&path).map(|old| &old == bytes).unwrap_or(false) {
            continue;
        }
        write_atomic(&path, bytes)?;
        report.written.push(rel.clone());
    }
    let referenced: BTreeSet<String> = doc
        .assets
        .values()
        .map(|a| normalize_asset_path(&a.path))
        .collect();
    for (rel, d) in &scan {
        if !rel.ends_with(".png") || images.iter().any(|(r, _)| r == rel) {
            continue;
        }
        // Only our own image PNGs at their canonical path (`<IMAGE_DIR>/<slug>/<16hex>.png`
        // whose embedded id matches the file name) that no asset refers to are ever removed.
        let DiskFile::Usable(id) = d else { continue };
        if !is_canonical_image_path(rel, *id) || referenced.contains(rel) || failed_ids.contains(id)
        {
            continue;
        }
        let path = dir.join(rel);
        fs::remove_file(&path).map_err(|e| FormatError::io(&path, e))?;
        report.removed.push(rel.clone());
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir(parent); // only succeeds when empty
        }
    }
    // An image just written to its standard path leaves any earlier copy of the same id at a
    // non-standard path as a duplicate; set that copy aside so the next save is not refused.
    let saved_ids: BTreeSet<u64> = doc
        .images
        .keys()
        .map(|i| i.raw().get())
        .filter(|i| !failed_ids.contains(i))
        .collect();
    for (rel, d) in &scan {
        let DiskFile::Usable(id) = d else { continue };
        if !rel.ends_with(".png")
            || images.iter().any(|(r, _)| r == rel)
            || is_canonical_image_path(rel, *id)
            || !saved_ids.contains(id)
        {
            continue;
        }
        let mut target = format!("{rel}.discarded");
        let mut n = 1;
        while dir.join(&target).exists() {
            n += 1;
            target = format!("{rel}.discarded{n}");
        }
        let (from, to) = (dir.join(rel), dir.join(&target));
        fs::rename(&from, &to).map_err(|e| FormatError::io(&from, e))?;
        report.removed.push(rel.clone());
    }
    for (rel, d) in &scan {
        if rel.ends_with(".ron")
            && matches!(d, DiskFile::Usable(_))
            && !files.iter().any(|(r, _)| r == rel)
        {
            let path = dir.join(rel);
            fs::remove_file(&path).map_err(|e| FormatError::io(&path, e))?;
            report.removed.push(rel.clone());
        }
    }
    crate::journal::discard_journal_files(dir)?;
    report.project_hash = hash_project_files(dir)?;
    Ok(report)
}

impl LoadedProject {
    /// Save this loaded document, refusing while the load left the project
    /// read-only (missing/unparseable `project.ron`, newer schema file).
    /// `save_project` repeats the on-disk safety checks.
    pub fn save(&self, dir: &Path) -> Result<SaveReport, FormatError> {
        if let Some(why) = &self.report.read_only {
            return Err(FormatError::Refused(format!("project is read-only: {why}")));
        }
        save_project(&self.doc, dir)
    }
}

/// Fingerprint of the saved project files: FNV-1a 64 over the sorted
/// relative paths and bytes of `project.ron`, `skeletons/*.ron`,
/// `clips/*.ron`, `assets/images/*.ron` and the drawn-image PNGs under `assets/images/`.
pub fn hash_project_files(dir: &Path) -> Result<u64, FormatError> {
    let mut rels: Vec<String> = Vec::new();
    if dir.join(PROJECT_FILE).is_file() {
        rels.push(PROJECT_FILE.into());
    }
    for sub in [SKELETON_DIR, CLIP_DIR, IMAGE_DIR] {
        rels.extend(
            list_ron(&dir.join(sub))
                .into_iter()
                .map(|n| format!("{sub}/{n}")),
        );
    }
    // Petunia's own image PNGs, damaged ones included (by raw bytes): other PNGs under the
    // folder are user art.
    rels.extend(scan_image_pngs(dir).into_iter().map(|(rel, _)| rel));
    rels.sort();
    let mut h = Fnv64::new();
    for rel in rels {
        let path: PathBuf = dir.join(&rel);
        let bytes = fs::read(&path).map_err(|e| FormatError::io(&path, e))?;
        h.update(rel.as_bytes());
        h.update(&[0]);
        h.update(&(bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    Ok(h.finish())
}
