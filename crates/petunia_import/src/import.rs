//! First import: Aseprite file -> one transaction, and PNG -> one slot.

use std::collections::{BTreeMap, BTreeSet};

use petunia_core::clip::{AnimationClip, TrackTarget};
use petunia_core::doc::{Command, Document};
use petunia_core::glam::Vec2;
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;

use crate::ase::{AsepriteFile, parse_aseprite};
use crate::plan::{CelGroup, LayerPlan, Plan, PlanKind, PlanNode, plan, plan_psd};
use crate::png_io::{decode_png, encode_png};
use crate::psd::{PsdFile, parse_psd};
use crate::*;

/// True if some attachment of `doc` was imported from `asset`.
pub(crate) fn asset_in_use(doc: &Document, asset: AssetId) -> bool {
    doc.skeletons.values().any(|s| {
        s.skins.values().any(|k| {
            k.attachments.values().any(|a| match a {
                Attachment::Sprite { import, .. }
                | Attachment::Sequence { import, .. }
                | Attachment::Mesh { import, .. }
                | Attachment::Hitbox { import, .. } => {
                    import.as_ref().is_some_and(|i| i.file == asset)
                }
            })
        })
    })
}

pub(crate) fn find_asset(doc: &Document, path: &str) -> Option<AssetId> {
    doc.assets
        .iter()
        .find(|(_, a)| a.path == path)
        .map(|(i, _)| *i)
}

/// Layer tree of `sk` (children of each parent, bottom to top) and its clipping slots.
pub(crate) fn layer_tree(
    sk: &Skeleton,
) -> (
    BTreeMap<Option<LayerGroupId>, Vec<LayerNode>>,
    BTreeSet<SlotId>,
) {
    let mut tree = BTreeMap::new();
    tree.insert(None, sk.layers.clone());
    for (g, grp) in &sk.layer_groups {
        tree.insert(Some(*g), grp.children.clone());
    }
    let clipping = sk
        .slots
        .iter()
        .filter(|(_, s)| s.clip_to_below)
        .map(|(id, _)| *id)
        .collect();
    (tree, clipping)
}

/// Insert `node` into the children of `parent` at `index` (clamped to the list length).
pub(crate) fn insert_node(
    tree: &mut BTreeMap<Option<LayerGroupId>, Vec<LayerNode>>,
    parent: Option<LayerGroupId>,
    index: u32,
    node: LayerNode,
) {
    let list = tree.entry(parent).or_default();
    list.insert((index as usize).min(list.len()), node);
}

/// True if a clipping layer placed at `index` among `siblings` has a base: the nearest node
/// below it that is not a clipping layer must be a layer. A group, or the bottom of the list,
/// leaves no base. This is the rule core checks in `Skeleton::invalid_clip_slots`.
pub(crate) fn has_clip_base(
    siblings: &[LayerNode],
    index: usize,
    clipping: &BTreeSet<SlotId>,
) -> bool {
    for n in siblings[..index.min(siblings.len())].iter().rev() {
        match n {
            LayerNode::Layer(s) if clipping.contains(s) => {}
            LayerNode::Layer(_) => return true,
            LayerNode::Group(_) => return false,
        }
    }
    false
}

/// Warning for a PSD layer whose clipping flag could not be applied.
pub(crate) fn clip_warning(path: &[String]) -> String {
    format!(
        "{:?} is clipped to the layer below, but no non-clipping layer below it in its group; clipping not set",
        path.join("/")
    )
}

/// Ops that add one new image layer: cel assets, slot, `Sequence` attachment, default attachment.
/// `clip_to_below` is the decision made by the caller (see `has_clip_base`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_layer(
    ops: &mut Vec<Command>,
    files: &mut Vec<ImageFile>,
    ids: &mut IdGen,
    skeleton: SkeletonId,
    skin: SkinId,
    bone: BoneId,
    source: AssetId,
    node: &PlanNode,
    lp: &LayerPlan,
    parent: Option<LayerGroupId>,
    index: u32,
    local_transform: Transform2D,
    clip_to_below: bool,
) -> (SlotId, AttachmentId, Vec<CelId>) {
    let name = node.path.last().cloned().unwrap_or_default();
    let slot: SlotId = ids.mint();
    let att: AttachmentId = ids.mint();
    let mut cels = BTreeMap::new();
    let mut cel_ids = Vec::new();
    for g in &lp.cels {
        let cel: CelId = ids.mint();
        let asset: AssetId = ids.mint();
        let path = cel_path(&name, att, cel);
        ops.push(Command::SetAsset {
            id: asset,
            asset: Some(petunia_core::doc::AssetRef { path: path.clone() }),
        });
        files.push(ImageFile {
            path,
            bytes: encode_png(g.width, g.height, &g.rgba),
        });
        cels.insert(cel, new_cel(asset, g));
        cel_ids.push(cel);
    }
    let mut s = Slot::new(name, bone);
    s.color = [1.0, 1.0, 1.0, lp.opacity];
    s.blend_mode = lp.blend;
    s.clip_to_below = clip_to_below;
    ops.push(Command::AddSlot {
        skeleton,
        id: slot,
        slot: s,
        parent,
        index,
    });
    ops.push(Command::SetAttachment {
        skeleton,
        skin,
        slot,
        attachment: att,
        payload: Some(Attachment::Sequence {
            cels,
            local_transform,
            import: Some(ImportSource {
                file: source,
                layer_path: node.path.clone(),
                frame: None,
            }),
        }),
    });
    ops.push(Command::SetSlotDefaultAttachment {
        skeleton,
        slot,
        attachment: Some(att),
    });
    (slot, att, cel_ids)
}

pub(crate) fn new_cel(asset: AssetId, g: &CelGroup) -> Cel {
    Cel {
        source: CelSource::Asset {
            asset,
            region: None,
            frame: Some(g.first_frame()),
        },
        offset: Vec2::new(g.x as f32, g.y as f32),
    }
}

/// Parse and import an Aseprite file. See the crate docs for the mapping.
pub fn import_aseprite(
    doc: &Document,
    bytes: &[u8],
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let file = parse_aseprite(bytes)?;
    import_parsed(doc, &file, opts, ids)
}

/// Import an already parsed file.
pub fn import_parsed(
    doc: &Document,
    file: &AsepriteFile,
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let clip_name = opts
        .clip_name
        .clone()
        .unwrap_or_else(|| file_stem(&opts.source_path));
    let plan = plan(file, &clip_name, doc.settings.default_fps);
    import_plan(doc, &plan, file.width, file.height, opts, ids)
}

/// Parse and import a Photoshop file. Same mapping as a single-frame Aseprite file; see
/// the crate docs.
pub fn import_psd(
    doc: &Document,
    bytes: &[u8],
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let file = parse_psd(bytes)?;
    import_psd_parsed(doc, &file, opts, ids)
}

/// Import an already parsed Photoshop file.
pub fn import_psd_parsed(
    doc: &Document,
    file: &PsdFile,
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let clip_name = opts
        .clip_name
        .clone()
        .unwrap_or_else(|| file_stem(&opts.source_path));
    let plan = plan_psd(file, &clip_name, doc.settings.default_fps);
    import_plan(doc, &plan, file.width, file.height, opts, ids)
}

fn import_plan(
    doc: &Document,
    plan: &Plan,
    width: u32,
    height: u32,
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let mut ops: Vec<Command> = Vec::new();
    let mut files = Vec::new();
    let local_transform = crate::origin_transform(opts.origin, width, height);
    let mut report = ImportReport {
        warnings: plan.warnings.clone(),
        hidden_layers: plan.hidden.clone(),
        clipped_layers: plan.clipped(),
        ..Default::default()
    };
    // Source file asset.
    let source = match find_asset(doc, &opts.source_path) {
        Some(a) if asset_in_use(doc, a) => {
            return Err(ImportError::AlreadyImported(opts.source_path.clone()));
        }
        Some(a) => a,
        None => {
            let a: AssetId = ids.mint();
            ops.push(Command::SetAsset {
                id: a,
                asset: Some(petunia_core::doc::AssetRef {
                    path: opts.source_path.clone(),
                }),
            });
            a
        }
    };
    report.source_asset = Some(source);

    // Target skeleton.
    let (skeleton, bone, skin, mut counts) = match &opts.target {
        ImportTarget::NewSkeleton { name } => {
            let sid: SkeletonId = ids.mint();
            let root: BoneId = ids.mint();
            let skin: SkinId = ids.mint();
            ops.push(Command::AddSkeleton {
                id: sid,
                skeleton: Skeleton::new_2d(name.clone(), root, skin),
            });
            (sid, root, skin, BTreeMap::new())
        }
        ImportTarget::Existing { skeleton, bone } => {
            let sk = doc
                .skeletons
                .get(skeleton)
                .ok_or(ImportError::SkeletonNotFound(*skeleton))?;
            let bone = bone.unwrap_or(sk.root_bone);
            if !sk.bones.contains_key(&bone) {
                return Err(ImportError::BoneNotFound(bone));
            }
            let mut counts: BTreeMap<Option<LayerGroupId>, u32> = BTreeMap::new();
            counts.insert(None, sk.layers.len() as u32);
            for (g, grp) in &sk.layer_groups {
                counts.insert(Some(*g), grp.children.len() as u32);
            }
            (*skeleton, bone, sk.default_skin, counts)
        }
    };
    report.skeleton = Some(skeleton);

    // Layer tree as the ops below will leave it, for the clipping decisions.
    let (mut tree, mut clipping) = match doc.skeletons.get(&skeleton) {
        Some(sk) => layer_tree(sk),
        None => (BTreeMap::new(), BTreeSet::new()),
    };

    // Layers and groups.
    enum Made {
        Group(LayerGroupId),
        Layer(SlotId, AttachmentId, Vec<CelId>),
    }
    let mut made: Vec<Made> = Vec::with_capacity(plan.nodes.len());
    for node in &plan.nodes {
        let parent = node.parent.map(|p| match &made[p] {
            Made::Group(g) => *g,
            Made::Layer(..) => unreachable!("parents are groups"),
        });
        let index = {
            let c = counts.entry(parent).or_insert(0);
            let i = *c;
            *c += 1;
            i
        };
        let name = node.path.last().cloned().unwrap_or_default();
        match &node.kind {
            PlanKind::Group { opacity } => {
                let g: LayerGroupId = ids.mint();
                ops.push(Command::AddLayerGroup {
                    skeleton,
                    id: g,
                    name: name.clone(),
                    parent,
                    index,
                });
                if *opacity != 1.0 {
                    ops.push(Command::SetLayerGroup {
                        skeleton,
                        group: g,
                        name,
                        opacity: *opacity,
                    });
                }
                insert_node(&mut tree, parent, index, LayerNode::Group(g));
                tree.insert(Some(g), Vec::new());
                counts.insert(Some(g), 0);
                made.push(Made::Group(g));
            }
            PlanKind::Layer(lp) => {
                let siblings = tree.get(&parent).map(Vec::as_slice).unwrap_or(&[]);
                let clip = lp.clip_to_below && has_clip_base(siblings, index as usize, &clipping);
                if lp.clip_to_below && !clip {
                    report.warnings.push(clip_warning(&node.path));
                }
                let (slot, att, cel_ids) = add_layer(
                    &mut ops,
                    &mut files,
                    ids,
                    skeleton,
                    skin,
                    bone,
                    source,
                    node,
                    lp,
                    parent,
                    index,
                    local_transform,
                    clip,
                );
                insert_node(&mut tree, parent, index, LayerNode::Layer(slot));
                if clip {
                    clipping.insert(slot);
                }
                report.slots.push((node.path.clone(), slot));
                made.push(Made::Layer(slot, att, cel_ids));
            }
        }
    }

    // Clips.
    for pc in &plan.clips {
        let mut clip = AnimationClip::new(pc.name.clone(), skeleton, pc.duration, pc.fps_hint);
        clip.looping = pc.looping;
        for (node, m) in plan.nodes.iter().zip(&made) {
            if let (PlanKind::Layer(lp), Made::Layer(slot, att, cel_ids)) = (&node.kind, m) {
                if let Some(t) = lp.track(pc, cel_ids) {
                    clip.tracks.insert(TrackTarget::Cel(*slot, *att), t);
                }
            }
        }
        let id: ClipId = ids.mint();
        report.clips.push((pc.name.clone(), id));
        ops.push(Command::AddClip { id, clip });
    }

    Ok(ImportOutput {
        command: Command::Transaction {
            label: format!("Import {}", file_stem(&opts.source_path)),
            ops,
        },
        files,
        report,
    })
}

/// Import a PNG as one slot showing a `Sprite` attachment.
///
/// A PNG is one still image, so `Sprite` fits better than a one-cel `Sequence`: the project's
/// own PNG file is the asset (no copy is written, `files` is empty), there is no cel id or
/// track to maintain, and live reload is just reloading that texture. The pivot is the
/// point chosen by `opts.origin` (the image centre for `Center`).
pub fn import_png(
    doc: &Document,
    bytes: &[u8],
    opts: &ImportOptions,
    ids: &mut IdGen,
) -> Result<ImportOutput, ImportError> {
    let img = decode_png(bytes)?;
    let name = file_stem(&opts.source_path);
    let mut ops = Vec::new();
    let mut report = ImportReport::default();

    let asset = match find_asset(doc, &opts.source_path) {
        Some(a) if asset_in_use(doc, a) => {
            return Err(ImportError::AlreadyImported(opts.source_path.clone()));
        }
        Some(a) => a,
        None => {
            let a: AssetId = ids.mint();
            ops.push(Command::SetAsset {
                id: a,
                asset: Some(petunia_core::doc::AssetRef {
                    path: opts.source_path.clone(),
                }),
            });
            a
        }
    };
    let (skeleton, bone, skin, index) = match &opts.target {
        ImportTarget::NewSkeleton { name: sk_name } => {
            let sid: SkeletonId = ids.mint();
            let root: BoneId = ids.mint();
            let skin: SkinId = ids.mint();
            ops.push(Command::AddSkeleton {
                id: sid,
                skeleton: Skeleton::new_2d(sk_name.clone(), root, skin),
            });
            (sid, root, skin, 0)
        }
        ImportTarget::Existing { skeleton, bone } => {
            let sk = doc
                .skeletons
                .get(skeleton)
                .ok_or(ImportError::SkeletonNotFound(*skeleton))?;
            let bone = bone.unwrap_or(sk.root_bone);
            if !sk.bones.contains_key(&bone) {
                return Err(ImportError::BoneNotFound(bone));
            }
            (*skeleton, bone, sk.default_skin, sk.layers.len() as u32)
        }
    };
    let slot: SlotId = ids.mint();
    let att: AttachmentId = ids.mint();
    ops.push(Command::AddSlot {
        skeleton,
        id: slot,
        slot: Slot::new(name.clone(), bone),
        parent: None,
        index,
    });
    ops.push(Command::SetAttachment {
        skeleton,
        skin,
        slot,
        attachment: att,
        payload: Some(Attachment::Sprite {
            asset,
            region: None,
            pivot: match opts.origin {
                ImportOrigin::TopLeft => Vec2::ZERO,
                ImportOrigin::Center => Vec2::new(img.width as f32 / 2.0, img.height as f32 / 2.0),
                ImportOrigin::BottomCenter => Vec2::new(img.width as f32 / 2.0, img.height as f32),
            },
            local_transform: Transform2D::IDENTITY,
            import: Some(ImportSource {
                file: asset,
                layer_path: vec![name.clone()],
                frame: None,
            }),
        }),
    });
    ops.push(Command::SetSlotDefaultAttachment {
        skeleton,
        slot,
        attachment: Some(att),
    });
    report.skeleton = Some(skeleton);
    report.source_asset = Some(asset);
    report.slots.push((vec![name.clone()], slot));
    Ok(ImportOutput {
        command: Command::Transaction {
            label: format!("Import {name}"),
            ops,
        },
        files: Vec::new(),
        report,
    })
}
