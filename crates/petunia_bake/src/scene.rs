//! A skeleton compiled together with the pixels of every region it can show.

use std::collections::BTreeMap;

use petunia_core::clip::AnimationClip;
use petunia_core::doc::Document;
use petunia_core::id::{ClipId, SkeletonId};
use petunia_core::runtime::{
    CompiledAttachmentKind, CompiledClip, CompiledRig, compile_clip, compile_rig,
};
use petunia_core::skeleton::{Attachment, CelSource};

use crate::error::BakeError;
use crate::image::{Image, Rect};
use crate::source::{ImageSource, raster_to_image};

/// The pixels behind one compiled region index (a sprite, a cel, or several linked cels).
#[derive(Clone, Debug)]
pub struct Region {
    /// Authored pixels (an asset's `region` sub-rect already cropped out).
    pub image: Image,
    /// Position of `image`'s top-left corner relative to where a sprite or cel would put it.
    /// Zero for asset images; the tile bounding-box corner for raster cels.
    pub origin: (i32, i32),
    /// Bounding box of non-transparent pixels inside `image`; a 1x1 rect at the origin when empty.
    pub content: Rect,
}

/// A compiled skeleton plus its region pixels. Everything the CPU renderer needs.
#[derive(Clone, Debug)]
pub struct Scene {
    pub skeleton: SkeletonId,
    pub rig: CompiledRig,
    /// Indexed by the region numbers in `rig.attachments`.
    pub regions: Vec<Region>,
    /// `ProjectSettings::pixel_mode`.
    pub pixel_mode: bool,
    /// `ProjectSettings::default_fps`.
    pub default_fps: f32,
}

/// A compiled clip with the frame rate its author asked for.
#[derive(Clone, Debug)]
pub struct SceneClip {
    pub clip: CompiledClip,
    pub fps: f32,
}

impl Scene {
    /// Compile `skeleton` (default skin) and load the pixels of every region it references.
    pub fn new(
        doc: &Document,
        skeleton: SkeletonId,
        images: &dyn ImageSource,
    ) -> Result<Scene, BakeError> {
        let sk = doc
            .skeletons
            .get(&skeleton)
            .ok_or(BakeError::MissingSkeleton(skeleton))?;
        let rig = compile_rig(sk)?;
        let sources = region_sources(doc, skeleton, &rig);
        let mut cache: BTreeMap<petunia_core::id::AssetId, Image> = BTreeMap::new();
        let mut regions = Vec::with_capacity(sources.len());
        for src in &sources {
            let (image, origin) = match src {
                CelSource::Asset { asset, region, .. } => {
                    if !cache.contains_key(asset) {
                        let img = images.load(*asset).ok_or(BakeError::MissingAsset(*asset))?;
                        cache.insert(*asset, img);
                    }
                    let full = &cache[asset];
                    let img = match region {
                        None => full.clone(),
                        Some([x, y, w, h]) => {
                            let fits = x.checked_add(*w).is_some_and(|r| r <= full.width)
                                && y.checked_add(*h).is_some_and(|b| b <= full.height);
                            if !fits || *w == 0 || *h == 0 {
                                return Err(BakeError::BadRegion {
                                    asset: *asset,
                                    region: [*x, *y, *w, *h],
                                    image: [full.width, full.height],
                                });
                            }
                            full.crop(Rect::new(*x as i32, *y as i32, *w, *h))
                        }
                    };
                    (img, (0, 0))
                }
                CelSource::Raster(id) => {
                    let r = doc.images.get(id).ok_or(BakeError::MissingRaster(*id))?;
                    raster_to_image(r)
                }
            };
            let (image, content) = if image.is_empty() {
                (Image::new(1, 1), Rect::new(0, 0, 1, 1))
            } else {
                let content = image
                    .content_bounds()
                    .unwrap_or_else(|| Rect::new(0, 0, 1, 1));
                (image, content)
            };
            regions.push(Region {
                image,
                origin,
                content,
            });
        }
        Ok(Scene {
            skeleton,
            rig,
            regions,
            pixel_mode: doc.settings.pixel_mode,
            default_fps: doc.settings.default_fps,
        })
    }

    /// Compile an authoring clip onto this scene's rig.
    pub fn compile_clip(&self, clip: &AnimationClip) -> Result<SceneClip, BakeError> {
        let compiled = compile_clip(&self.rig, clip)?;
        let fps = if clip.fps_hint.is_finite() && clip.fps_hint > 0.0 {
            clip.fps_hint
        } else {
            self.default_fps
        };
        Ok(SceneClip {
            clip: compiled,
            fps,
        })
    }

    /// Compile clips by id; `None` means every clip of this skeleton, in id order.
    pub fn compile_clips(
        &self,
        doc: &Document,
        ids: Option<&[ClipId]>,
    ) -> Result<Vec<(ClipId, SceneClip)>, BakeError> {
        let ids: Vec<ClipId> = match ids {
            Some(ids) => ids.to_vec(),
            None => doc
                .clips
                .iter()
                .filter(|(_, c)| c.skeleton == self.skeleton)
                .map(|(id, _)| *id)
                .collect(),
        };
        ids.into_iter()
            .map(|id| {
                let clip = doc.clips.get(&id).ok_or(BakeError::MissingClip(id))?;
                if clip.skeleton != self.skeleton {
                    return Err(BakeError::ClipSkeletonMismatch(id));
                }
                Ok((id, self.compile_clip(clip)?))
            })
            .collect()
    }
}

/// Recover what each compiled region index stands for. `compile_rig` numbers regions in
/// first-use order and shares one region between linked cels; this walks the compiled
/// attachments with the rig's id table and reads the payload back from the default skin.
pub fn region_sources(doc: &Document, skeleton: SkeletonId, rig: &CompiledRig) -> Vec<CelSource> {
    let mut out: Vec<Option<CelSource>> = Vec::new();
    let mut put = |idx: u32, src: CelSource| {
        let idx = idx as usize;
        if out.len() <= idx {
            out.resize(idx + 1, None);
        }
        out[idx].get_or_insert(src);
    };
    let (Some(sk), Some(ids)) = (doc.skeletons.get(&skeleton), rig.ids.as_ref()) else {
        return Vec::new();
    };
    // The default skin's payloads, then every other skin's replacements: all of them can show.
    let mut visit = |kind: &CompiledAttachmentKind,
                     payload: &Attachment,
                     cel_ids: &[petunia_core::id::CelId]| match (kind, payload)
    {
        (
            CompiledAttachmentKind::Sprite { region, .. },
            Attachment::Sprite {
                asset, region: r, ..
            },
        ) => put(
            *region,
            CelSource::Asset {
                asset: *asset,
                region: *r,
                frame: None,
            },
        ),
        (
            CompiledAttachmentKind::Mesh(mesh),
            Attachment::Mesh {
                asset, region: r, ..
            },
        ) => put(
            mesh.region,
            CelSource::Asset {
                asset: *asset,
                region: *r,
                frame: None,
            },
        ),
        (CompiledAttachmentKind::Sequence { cels }, Attachment::Sequence { cels: src, .. }) => {
            // Compiled cels follow the attachment's canonical cel-ID order (see `RigIds::cels`);
            // a cel the payload lacks is a fallback or empty and is covered elsewhere.
            for (cc, cid) in cels.iter().zip(cel_ids) {
                let Some(cel) = src.get(cid) else {
                    continue;
                };
                let s = match &cel.source {
                    CelSource::Asset { asset, region, .. } => CelSource::Asset {
                        asset: *asset,
                        region: *region,
                        frame: None,
                    },
                    other => other.clone(),
                };
                put(cc.region, s);
            }
        }
        _ => {}
    };
    for (i, att) in rig.attachments.iter().enumerate() {
        let Some(&(slot, aid)) = ids.attachments.get(i) else {
            continue;
        };
        if let Some(payload) = sk.attachment(sk.default_skin, slot, aid) {
            visit(&att.kind, payload, &ids.cels[i]);
        }
    }
    for (skin_id, skin) in ids.skins.iter().zip(&rig.skins) {
        let Some(authoring) = sk.skins.get(skin_id) else {
            continue;
        };
        for e in &skin.attachments {
            let Some(&(slot, aid)) = ids.attachments.get(e.attachment as usize) else {
                continue;
            };
            if let Some(payload) = authoring.attachments.get(&(slot, aid)) {
                visit(&e.payload.kind, payload, &ids.cels[e.attachment as usize]);
            }
        }
    }
    out.into_iter()
        .map(|s| {
            s.unwrap_or(CelSource::Asset {
                asset: petunia_core::id::AssetId::from_u64(u64::MAX),
                region: None,
                frame: None,
            })
        })
        .collect()
}
