//! Live reload: diff a re-parsed Aseprite file against the document and emit only changes.
//!
//! Matching:
//! - layers by `ImportSource::layer_path` (names from the top group down; duplicate sibling
//!   names get a ` (2)` suffix at import time, so paths are unique);
//! - groups by name path in the layer tree;
//! - cels of a layer by pixels first (same pixels keep their `CelId`, a moved cel only gets a
//!   new offset), then by source frame (same frame with new pixels keeps its `CelId`, and
//!   its PNG is rewritten);
//! - clips by name (tag name, or the file name for a tagless file).
//!
//! Never touched: bones, bone tracks, slot->bone assignment, slot names, colours and blend
//! modes, group names and opacities, tracks of clips the file did not produce. Layers that
//! left the file are reported, not deleted.

use std::collections::{BTreeMap, BTreeSet};

use petunia_core::clip::{Track, TrackTarget};
use petunia_core::doc::{AssetRef, Command, Document};
use petunia_core::id::*;
use petunia_core::skeleton::*;

use crate::ase::{AsepriteFile, parse_aseprite};
use crate::import::{
    add_layer, clip_warning, find_asset, has_clip_base, insert_node, layer_tree, new_cel,
};
use crate::plan::{CelGroup, Plan, PlanKind, plan, plan_psd};
use crate::png_io::{decode_png, encode_png};
use crate::psd::{PsdFile, parse_psd};
use crate::*;

/// Reads existing project files so reimport can tell which cel pixels changed.
pub trait AssetReader {
    /// Bytes of a project-relative path, or `None` if missing.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

impl<F: Fn(&str) -> Option<Vec<u8>>> AssetReader for F {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self(path)
    }
}

impl AssetReader for BTreeMap<String, Vec<u8>> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.get(path).cloned()
    }
}

struct OldCel {
    id: CelId,
    cel: Cel,
    asset: AssetId,
    path: String,
    /// Decoded pixels, `None` if the file could not be read.
    pixels: Option<(u32, u32, Vec<u8>)>,
}

enum Made {
    Group(Option<LayerGroupId>),
    Layer(SlotId, AttachmentId, Vec<CelId>),
}

/// Parse `bytes` and reimport. See the module docs.
pub fn reimport(
    doc: &Document,
    bytes: &[u8],
    source_path: &str,
    clip_name: Option<&str>,
    origin: ImportOrigin,
    ids: &mut IdGen,
    reader: &dyn AssetReader,
) -> Result<ImportOutput, ImportError> {
    let file = parse_aseprite(bytes)?;
    reimport_parsed(doc, &file, source_path, clip_name, origin, ids, reader)
}

/// Parse a Photoshop file and reimport it. Layers are matched by path like Aseprite layers.
pub fn reimport_psd(
    doc: &Document,
    bytes: &[u8],
    source_path: &str,
    clip_name: Option<&str>,
    origin: ImportOrigin,
    ids: &mut IdGen,
    reader: &dyn AssetReader,
) -> Result<ImportOutput, ImportError> {
    let file = parse_psd(bytes)?;
    reimport_psd_parsed(doc, &file, source_path, clip_name, origin, ids, reader)
}

/// Reimport an already parsed Photoshop file.
pub fn reimport_psd_parsed(
    doc: &Document,
    file: &PsdFile,
    source_path: &str,
    clip_name: Option<&str>,
    origin: ImportOrigin,
    ids: &mut IdGen,
    reader: &dyn AssetReader,
) -> Result<ImportOutput, ImportError> {
    let clip_name = clip_name
        .map(str::to_string)
        .unwrap_or_else(|| file_stem(source_path));
    let plan = plan_psd(file, &clip_name, doc.settings.default_fps);
    reimport_plan(
        doc,
        &plan,
        file.width,
        file.height,
        source_path,
        origin,
        ids,
        reader,
    )
}

/// Reimport an already parsed file. `source_path` is the project-relative path the file was
/// first imported with.
pub fn reimport_parsed(
    doc: &Document,
    file: &AsepriteFile,
    source_path: &str,
    clip_name: Option<&str>,
    origin: ImportOrigin,
    ids: &mut IdGen,
    reader: &dyn AssetReader,
) -> Result<ImportOutput, ImportError> {
    let clip_name = clip_name
        .map(str::to_string)
        .unwrap_or_else(|| file_stem(source_path));
    let plan = plan(file, &clip_name, doc.settings.default_fps);
    reimport_plan(
        doc,
        &plan,
        file.width,
        file.height,
        source_path,
        origin,
        ids,
        reader,
    )
}

#[allow(clippy::too_many_arguments)]
fn reimport_plan(
    doc: &Document,
    plan: &Plan,
    width: u32,
    height: u32,
    source_path: &str,
    origin: ImportOrigin,
    ids: &mut IdGen,
    reader: &dyn AssetReader,
) -> Result<ImportOutput, ImportError> {
    let not_imported = || ImportError::NotImported(source_path.to_string());
    let src = find_asset(doc, source_path).ok_or_else(not_imported)?;
    let imported_by = |sk: &Skeleton| -> BTreeMap<Vec<String>, (SlotId, AttachmentId)> {
        let mut m = BTreeMap::new();
        if let Some(skin) = sk.skins.get(&sk.default_skin) {
            for ((slot, att), a) in &skin.attachments {
                if let Attachment::Sequence {
                    import: Some(i), ..
                } = a
                {
                    if i.file == src {
                        m.entry(i.layer_path.clone()).or_insert((*slot, *att));
                    }
                }
            }
        }
        m
    };
    let (skeleton, sk) = doc
        .skeletons
        .iter()
        .find(|(_, sk)| !imported_by(sk).is_empty())
        .map(|(i, s)| (*i, s))
        .ok_or_else(not_imported)?;
    let skin = sk.default_skin;
    let existing = imported_by(sk);

    let mut report = ImportReport {
        skeleton: Some(skeleton),
        source_asset: Some(src),
        warnings: plan.warnings.clone(),
        hidden_layers: plan.hidden.clone(),
        clipped_layers: plan.clipped(),
        ..Default::default()
    };
    let mut ops: Vec<Command> = Vec::new();
    let mut files: Vec<ImageFile> = Vec::new();
    // Cels the file no longer draws: (slot, attachment, cel, asset, path).
    let mut stale: Vec<(SlotId, AttachmentId, CelId, AssetId, String)> = Vec::new();

    // Layer tree as it will look while ops are applied, and group lookup by name path.
    let (mut tree, mut clipping) = layer_tree(sk);
    let initially_clipping = clipping.clone();
    let mut group_by_path: BTreeMap<Vec<String>, LayerGroupId> = BTreeMap::new();
    fn walk(
        sk: &Skeleton,
        nodes: &[LayerNode],
        prefix: &[String],
        out: &mut BTreeMap<Vec<String>, LayerGroupId>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        for n in nodes {
            if let LayerNode::Group(g) = n {
                if let Some(grp) = sk.layer_groups.get(g) {
                    let mut p = prefix.to_vec();
                    p.push(grp.name.clone());
                    walk(sk, &grp.children, &p, out, depth + 1);
                    out.entry(p).or_insert(*g);
                }
            }
        }
    }
    walk(sk, &sk.layers, &[], &mut group_by_path, 0);

    // Last placed sibling per plan parent, to position new nodes after it.
    let mut last_sibling: BTreeMap<Option<usize>, LayerNode> = BTreeMap::new();
    let mut made: Vec<Made> = Vec::with_capacity(plan.nodes.len());

    for node in &plan.nodes {
        let parent: Option<LayerGroupId> = node.parent.and_then(|p| match &made[p] {
            Made::Group(g) => *g,
            Made::Layer(..) => None,
        });
        let insert_at = |tree: &BTreeMap<Option<LayerGroupId>, Vec<LayerNode>>,
                         last: Option<LayerNode>| {
            let children = tree.get(&parent).map(|c| c.as_slice()).unwrap_or(&[]);
            match last.and_then(|l| children.iter().position(|c| *c == l)) {
                Some(i) => i as u32 + 1,
                None if last.is_some() => children.len() as u32,
                None => 0,
            }
        };
        let name = node.path.last().cloned().unwrap_or_default();
        match &node.kind {
            PlanKind::Group { opacity } => {
                if let Some(g) = group_by_path.get(&node.path) {
                    last_sibling.insert(node.parent, LayerNode::Group(*g));
                    made.push(Made::Group(Some(*g)));
                } else {
                    let g: LayerGroupId = ids.mint();
                    let index = insert_at(&tree, last_sibling.get(&node.parent).copied());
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
                    let list = tree.entry(parent).or_default();
                    list.insert((index as usize).min(list.len()), LayerNode::Group(g));
                    tree.insert(Some(g), Vec::new());
                    group_by_path.insert(node.path.clone(), g);
                    last_sibling.insert(node.parent, LayerNode::Group(g));
                    report.added_layers.push(node.path.clone());
                    made.push(Made::Group(Some(g)));
                }
            }
            PlanKind::Layer(lp) => match existing.get(&node.path) {
                None => {
                    let index = insert_at(&tree, last_sibling.get(&node.parent).copied());
                    // Only new layers get the flag; existing slots keep theirs.
                    let siblings = tree.get(&parent).map(Vec::as_slice).unwrap_or(&[]);
                    let clip =
                        lp.clip_to_below && has_clip_base(siblings, index as usize, &clipping);
                    if lp.clip_to_below && !clip {
                        report.warnings.push(clip_warning(&node.path));
                    }
                    let (slot, att, cel_ids) = add_layer(
                        &mut ops,
                        &mut files,
                        ids,
                        skeleton,
                        skin,
                        sk.root_bone,
                        src,
                        node,
                        lp,
                        parent,
                        index,
                        crate::origin_transform(origin, width, height),
                        clip,
                    );
                    insert_node(&mut tree, parent, index, LayerNode::Layer(slot));
                    if clip {
                        clipping.insert(slot);
                    }
                    last_sibling.insert(node.parent, LayerNode::Layer(slot));
                    report.slots.push((node.path.clone(), slot));
                    report.added_layers.push(node.path.clone());
                    report.added_cels += lp.cels.len();
                    made.push(Made::Layer(slot, att, cel_ids));
                }
                Some(&(slot, att)) => {
                    last_sibling.insert(node.parent, LayerNode::Layer(slot));
                    if lp.clip_to_below != initially_clipping.contains(&slot) {
                        report.warnings.push(format!(
                            "{:?}: the file {} this layer to the layer below, but Petunia keeps its clipping as it is",
                            node.path.join("/"),
                            if lp.clip_to_below { "clips" } else { "no longer clips" }
                        ));
                    }
                    report.slots.push((node.path.clone(), slot));
                    let Some(Attachment::Sequence { cels, .. }) = sk.attachment(skin, slot, att)
                    else {
                        made.push(Made::Layer(slot, att, Vec::new()));
                        continue;
                    };
                    if cels
                        .values()
                        .any(|c| !matches!(c.source, CelSource::Asset { .. }))
                    {
                        report.warnings.push(format!(
                            "{:?} was redrawn in Petunia; live reload skipped for it",
                            node.path.join("/")
                        ));
                        made.push(Made::Layer(slot, att, Vec::new()));
                        continue;
                    }
                    let old: Vec<OldCel> = cels
                        .iter()
                        .filter_map(|(id, cel)| {
                            let CelSource::Asset { asset, .. } = &cel.source else {
                                return None;
                            };
                            let path = doc.assets.get(asset)?.path.clone();
                            let pixels = reader
                                .read(&path)
                                .and_then(|b| decode_png(&b).ok())
                                .map(|i| (i.width, i.height, i.pixels));
                            Some(OldCel {
                                id: *id,
                                cel: cel.clone(),
                                asset: *asset,
                                path,
                                pixels,
                            })
                        })
                        .collect();
                    let (pair, used) = match_cels(lp.cels.as_slice(), &old);
                    let mut cel_ids = Vec::with_capacity(lp.cels.len());
                    for (g, p) in lp.cels.iter().zip(&pair) {
                        let Some(oi) = *p else {
                            let cel: CelId = ids.mint();
                            let asset: AssetId = ids.mint();
                            let path = cel_path(&name, att, cel);
                            ops.push(Command::SetAsset {
                                id: asset,
                                asset: Some(AssetRef { path: path.clone() }),
                            });
                            ops.push(Command::SetCel {
                                skeleton,
                                skin,
                                slot,
                                attachment: att,
                                cel,
                                payload: Some(new_cel(asset, g)),
                            });
                            files.push(ImageFile {
                                path,
                                bytes: encode_png(g.width, g.height, &g.rgba),
                            });
                            report.added_cels += 1;
                            cel_ids.push(cel);
                            continue;
                        };
                        let o = &old[oi];
                        // Matched cel: update offset / frame hint, rewrite the PNG if pixels differ.
                        let new = new_cel(o.asset, g);
                        if new != o.cel {
                            ops.push(Command::SetCel {
                                skeleton,
                                skin,
                                slot,
                                attachment: att,
                                cel: o.id,
                                payload: Some(new),
                            });
                        }
                        if !same_pixels(g, o) {
                            files.push(ImageFile {
                                path: o.path.clone(),
                                bytes: encode_png(g.width, g.height, &g.rgba),
                            });
                            report.changed_assets.push(o.asset);
                        }
                        cel_ids.push(o.id);
                    }
                    for (i, o) in old.iter().enumerate() {
                        if !used[i] {
                            stale.push((slot, att, o.id, o.asset, o.path.clone()));
                        }
                    }
                    made.push(Made::Layer(slot, att, cel_ids));
                }
            },
        }
    }

    // New nodes may have been inserted between an existing clipping layer and its base, which
    // core rejects. Unclip those slots first (in tree order, since an unclipped layer becomes
    // a base for the clipping layers above it).
    let mut unclip: Vec<Command> = Vec::new();
    for list in tree.values() {
        let mut has_base = false;
        for n in list {
            match n {
                LayerNode::Layer(s) if clipping.contains(s) => {
                    if !has_base {
                        if initially_clipping.contains(s) {
                            unclip.push(Command::SetSlotClip {
                                skeleton,
                                slot: *s,
                                clip_to_below: false,
                            });
                            let name = sk.slots.get(s).map(|x| x.name.as_str()).unwrap_or("");
                            report.warnings.push(format!(
                                "{name:?} lost the layer it was clipped to; clipping removed"
                            ));
                        }
                        has_base = true;
                    }
                }
                LayerNode::Layer(_) => has_base = true,
                LayerNode::Group(_) => has_base = false,
            }
        }
    }
    ops.splice(0..0, unclip);

    for path in existing.keys() {
        if !plan.nodes.iter().any(|n| &n.path == path) {
            report.missing_layers.push(path.clone());
        }
    }

    // Clips. A clip is "ours" when its name equals a tag name (or the tagless clip name).
    let mut managed: BTreeMap<ClipId, usize> = BTreeMap::new();
    for (ci, pc) in plan.clips.iter().enumerate() {
        if let Some((id, _)) = doc
            .clips
            .iter()
            .find(|(_, c)| c.skeleton == skeleton && c.name == pc.name)
        {
            managed.insert(*id, ci);
        }
    }
    // Cel tracks of layers that took part in the reimport (not skipped).
    let mut live_targets: BTreeSet<TrackTarget> = BTreeSet::new();
    for (node, m) in plan.nodes.iter().zip(&made) {
        if let (PlanKind::Layer(lp), Made::Layer(slot, att, cel_ids)) = (&node.kind, m) {
            if cel_ids.len() == lp.cels.len() {
                live_targets.insert(TrackTarget::Cel(*slot, *att));
            }
        }
    }
    for (ci, pc) in plan.clips.iter().enumerate() {
        let found = managed.iter().find(|(_, c)| **c == ci).map(|(id, _)| *id);
        let mut new_tracks: BTreeMap<TrackTarget, Track> = BTreeMap::new();
        for (node, m) in plan.nodes.iter().zip(&made) {
            if let (PlanKind::Layer(lp), Made::Layer(slot, att, cel_ids)) = (&node.kind, m) {
                if cel_ids.len() != lp.cels.len() {
                    continue; // layer skipped (redrawn in Petunia)
                }
                if let Some(t) = lp.track(pc, cel_ids) {
                    new_tracks.insert(TrackTarget::Cel(*slot, *att), t);
                }
            }
        }
        match found {
            None => {
                let id: ClipId = ids.mint();
                let mut clip = petunia_core::clip::AnimationClip::new(
                    pc.name.clone(),
                    skeleton,
                    pc.duration,
                    pc.fps_hint,
                );
                clip.looping = pc.looping;
                clip.tracks = new_tracks;
                report.clips.push((pc.name.clone(), id));
                ops.push(Command::AddClip { id, clip });
            }
            Some(id) => {
                let clip = &doc.clips[&id];
                report.clips.push((pc.name.clone(), id));
                if clip.duration != pc.duration {
                    ops.push(Command::SetClipSettings {
                        clip: id,
                        name: clip.name.clone(),
                        duration: pc.duration,
                        fps_hint: clip.fps_hint,
                        looping: clip.looping,
                    });
                }
                for (target, track) in new_tracks.clone() {
                    if clip.tracks.get(&target) != Some(&track) {
                        ops.push(Command::SetTrack {
                            clip: id,
                            target,
                            track,
                        });
                    }
                }
                // Layers that no longer have any drawing lose their (now useless) track.
                for t in &live_targets {
                    if clip.tracks.contains_key(t) && !new_tracks.contains_key(t) {
                        ops.push(Command::RemoveTrack {
                            clip: id,
                            target: t.clone(),
                        });
                    }
                }
            }
        }
    }

    // Stale cels go last, once no managed clip keys them.
    let mut keyed: BTreeSet<(SlotId, AttachmentId, CelId)> = BTreeSet::new();
    for (cid, clip) in &doc.clips {
        if clip.skeleton != skeleton {
            continue;
        }
        for (target, track) in &clip.tracks {
            let TrackTarget::Cel(s, a) = target else {
                continue;
            };
            let Track::Cel(keys) = track else { continue };
            if managed.contains_key(cid) && live_targets.contains(target) {
                continue; // replaced above
            }
            keyed.extend(keys.iter().filter_map(|k| k.value.map(|c| (*s, *a, c))));
        }
    }
    for (slot, att, cel, asset, path) in stale {
        if keyed.contains(&(slot, att, cel)) {
            report.kept_cels += 1;
            continue;
        }
        ops.push(Command::SetCel {
            skeleton,
            skin,
            slot,
            attachment: att,
            cel,
            payload: None,
        });
        if asset_refs(doc, asset) <= 1 {
            ops.push(Command::SetAsset {
                id: asset,
                asset: None,
            });
            report.orphaned_files.push(path);
        }
        report.removed_cels += 1;
    }
    report.changed_assets.sort();
    report.changed_assets.dedup();

    Ok(ImportOutput {
        command: Command::Transaction {
            label: format!("Reimport {}", file_stem(source_path)),
            ops,
        },
        files,
        report,
    })
}

fn same_pixels(g: &CelGroup, o: &OldCel) -> bool {
    matches!(&o.pixels, Some((w, h, px)) if *w == g.width && *h == g.height && px == g.rgba.as_ref())
}

/// How many attachments reference `asset` (as image or import source).
fn asset_refs(doc: &Document, asset: AssetId) -> usize {
    let mut n = 0;
    for sk in doc.skeletons.values() {
        for skin in sk.skins.values() {
            for a in skin.attachments.values() {
                match a {
                    Attachment::Sprite {
                        asset: x, import, ..
                    } => {
                        n += (*x == asset) as usize;
                        n += import.as_ref().is_some_and(|i| i.file == asset) as usize;
                    }
                    Attachment::Sequence { cels, import, .. } => {
                        n += cels
                            .values()
                            .filter(|c| matches!(&c.source, CelSource::Asset { asset: x, .. } if *x == asset))
                            .count();
                        n += import.as_ref().is_some_and(|i| i.file == asset) as usize;
                    }
                    Attachment::Mesh {
                        asset: x, import, ..
                    } => {
                        n += (*x == asset) as usize;
                        n += import.as_ref().is_some_and(|i| i.file == asset) as usize;
                    }
                    Attachment::Hitbox { import, .. } => {
                        n += import.as_ref().is_some_and(|i| i.file == asset) as usize;
                    }
                }
            }
        }
    }
    n
}

/// Pair new cel groups with existing cels: the matching old cel of each group, and which old
/// cels were used.
fn match_cels(groups: &[CelGroup], old: &[OldCel]) -> (Vec<Option<usize>>, Vec<bool>) {
    let mut used = vec![false; old.len()];
    let mut pair: Vec<Option<usize>> = vec![None; groups.len()];
    let offset_eq =
        |g: &CelGroup, o: &OldCel| o.cel.offset.x == g.x as f32 && o.cel.offset.y == g.y as f32;
    // A: same pixels and offset. B: same pixels. C: the old cel's source frame is shown by the group.
    for pass in 0..3 {
        for (gi, g) in groups.iter().enumerate() {
            if pair[gi].is_some() {
                continue;
            }
            let hit = old.iter().enumerate().find(|(oi, o)| {
                !used[*oi]
                    && match pass {
                        0 => same_pixels(g, o) && offset_eq(g, o),
                        1 => same_pixels(g, o),
                        _ => matches!(
                            &o.cel.source,
                            CelSource::Asset { frame: Some(f), .. } if g.frames.contains(f)
                        ),
                    }
            });
            if let Some((oi, _)) = hit {
                used[oi] = true;
                pair[gi] = Some(oi);
            }
        }
    }
    (pair, used)
}
